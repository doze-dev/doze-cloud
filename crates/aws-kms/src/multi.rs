//! Multi-Region keys: `ReplicateKey` and `UpdatePrimaryRegion`. A key made with `MultiRegion=true` (an `mrk-` id) is the primary of
//! a set; `ReplicateKey` makes a replica in another region with the same id and the same material, so what one seals the other
//! opens (the blob names the key id and the material, not the region). Each region's actor keeps its own keys; the set, which
//! region is primary and which hold replicas, is kept beside the key in every region of the set (`multiregion` table: the key
//! record keeps the shape it had).
//!
//! Work across regions is done by the service outside the actors (`Kms::ask`), from a [`Fanout`] the actor of the calling region
//! answers with: the replica is made in its region first (its answer is the call's), then the set's regions are told what changed,
//! then what the key shares (new material after a rotation, the rotation setting) goes to each replica. No actor waits on another.
//!
//! A region is told a [`Change`] and applies it to its own copy of the set, so two changes made at once both hold: no region
//! sends a set built from its own copy for the others to replace theirs with. The one region handed a whole set is one that
//! was away (a new replica, a replica whose deletion was cancelled): it says it is here to a region that stayed, which adds it,
//! tells the others, and hands it the set and the material as they are now.
//!
//! Shared, as on AWS: the id, the spec and usage, the material (a rotation of the primary reaches every replica) and the rotation
//! setting. Not shared: description, policy, tags, enabled state, aliases. Departures (`docs/port/aws/stages/ops1.md`): the primary
//! region changes at once, not after an `Updating` state; a primary with replicas cannot be scheduled for deletion here (AWS puts
//! it in `PendingReplicaDeletion` until the replicas are gone): delete the replicas first.

use std::collections::BTreeMap;

use aws_model_kms::keys::{
    ReplicateKeyRequest as Replicate, ReplicateKeyResponse as Replicated, Tag,
    UpdatePrimaryRegionRequest as UpdatePrimary,
};
use aws_wire::ApiError;
use aws_wire::handler::{empty, reply, request};
use aws_wire::service::{Call, Reply};
use serde::{Deserialize, Serialize};

use crate::core::{Answer, Ask, Core};
use crate::keys::{default_policy, invalid_state};
use crate::model::{Key, Material, State};
use crate::shown::creating;

/// A multi-Region key's set, as each region of it keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Set {
    pub(crate) primary: String,
    pub(crate) replicas: Vec<String>,
}

impl Set {
    /// Every region of the set, the primary first.
    pub(crate) fn regions(&self) -> Vec<String> {
        std::iter::once(self.primary.clone())
            .chain(self.replicas.iter().cloned())
            .collect()
    }
}

impl Set {
    /// Applies a change another region (or a call here) made.
    pub(crate) fn apply(&mut self, change: Change) {
        match change {
            Change::Join(region) => {
                if region != self.primary && !self.replicas.contains(&region) {
                    self.replicas.push(region);
                }
            }
            Change::Leave(region) => self.replicas.retain(|r| *r != region),
            Change::Primary(next) => {
                if next != self.primary {
                    self.replicas.retain(|r| *r != next);
                    let old = std::mem::replace(&mut self.primary, next);
                    self.replicas.push(old);
                }
            }
            Change::Whole(set) => *self = set,
        }
        // A region is never both: whatever order the changes came in.
        let primary = self.primary.clone();
        self.replicas.retain(|r| *r != primary);
    }
}

/// The most changes kept for a region between joining a set and being handed the whole of it (a few replicas made at once).
const MOST_SINCE: usize = 32;

/// A change to a set, as the regions of it are told.
#[derive(Clone, Debug)]
pub(crate) enum Change {
    /// A region holds a replica now.
    Join(String),
    /// A region's replica is scheduled for deletion.
    Leave(String),
    /// A replica's region is the primary now, and the primary's a replica.
    Primary(String),
    /// The set as a region that stayed in it holds it: only for a region that was away.
    Whole(Set),
}

/// What the regions of a multi-Region key share beside its id and spec: the material, every generation, and the rotation setting.
#[derive(Clone, Debug)]
pub(crate) struct Shared {
    pub(crate) materials: Vec<Open>,
    pub(crate) rotation_enabled: bool,
    pub(crate) rotation_days: i64,
    pub(crate) next_rotation_ms: Option<i64>,
}

/// A generation of material, open, on its way to another region (which seals it under its own sealing key).
#[derive(Clone, Debug)]
pub(crate) struct Open {
    pub(crate) id: String,
    pub(crate) plain: Vec<u8>,
    pub(crate) created_ms: i64,
    pub(crate) retired_by: Option<String>,
    pub(crate) retired_ms: Option<i64>,
}

/// What a replica is made from.
#[derive(Clone, Debug)]
pub(crate) struct Seed {
    pub(crate) key: Key,
    pub(crate) materials: Vec<Open>,
    pub(crate) account: String,
    pub(crate) set: Set,
}

/// The work a call leaves for other regions.
#[derive(Debug, Default)]
pub(crate) struct Fanout {
    /// A replica to make in a region; its answer is the call's.
    pub(crate) create: Option<(String, Box<Seed>)>,
    /// A region that holds a key (again), and the regions to say so to: the first that still holds the set adds it and tells
    /// the rest.
    pub(crate) here: Option<(String, String, Vec<String>)>,
    /// Changes to a key's set, each for the regions named.
    pub(crate) sets: Vec<(String, Change, Vec<String>)>,
    /// What a key shares now, for each region named.
    pub(crate) shared: Option<(String, Shared, Vec<String>)>,
}

fn unsupported(message: impl Into<String>) -> ApiError {
    ApiError::modeled("UnsupportedOperationException", message)
}

/// The region of a key's ARN.
pub(crate) fn region_of(arn: &str) -> &str {
    aws_core::arn::Arn::parse(arn)
        .map(|a| a.region)
        .unwrap_or_default()
}

impl Core {
    /// The set of a multi-Region key (a key with no record is the primary of a set of one).
    pub(crate) fn set_of(&self, key: &Key) -> Option<Set> {
        key.multi_region.then(|| {
            self.sets.get(&key.id).cloned().unwrap_or_else(|| Set {
                primary: region_of(&key.arn).to_owned(),
                replicas: Vec::new(),
            })
        })
    }

    /// Whether `key` is the replica of a multi-Region key.
    pub(crate) fn is_replica(&self, key: &Key) -> bool {
        self.set_of(key)
            .is_some_and(|s| s.primary != region_of(&key.arn))
    }

    /// The material of `key`, open, every generation.
    pub(crate) fn open_materials(&self, key: &Key) -> Result<Vec<Open>, ApiError> {
        key.materials
            .iter()
            .map(|m| {
                let plain = self
                    .sealer
                    .open(&m.sealed)
                    .ok_or_else(|| ApiError::internal("the key material could not be opened"))?;
                Ok(Open {
                    id: m.id.clone(),
                    plain,
                    created_ms: m.created_ms,
                    retired_by: m.retired_by.clone(),
                    retired_ms: m.retired_ms,
                })
            })
            .collect()
    }

    /// The key `given` names and its set, when the caller's region is the set's primary and the key is not pending deletion.
    fn primary(&self, call: &Call, given: &str) -> Result<(Key, Set), ApiError> {
        let key = self.key(call, given)?;
        let set = self.set_of(key).ok_or_else(|| {
            // Recorded (test_kms.py::test_multi_region_replica).
            unsupported(format!("{} is not a multi-region key.", key.arn))
        })?;
        if set.primary != call.caller.region {
            // Recorded (test_kms.py::test_multi_region_replica).
            return Err(unsupported(format!(
                "{} is not a multi-region primary key.",
                key.arn
            )));
        }
        if key.state == State::PendingDeletion {
            return Err(invalid_state(format!("{} is pending deletion.", key.arn)));
        }
        Ok((key.clone(), set))
    }

    pub(crate) fn replicate_key(&mut self, call: &Call) -> Reply {
        let v = request::<Replicate>(call)?;
        let given = v.get(Replicate::KEY_ID).unwrap_or_default();
        let region = v
            .get(Replicate::REPLICA_REGION)
            .unwrap_or_default()
            .to_owned();
        self.ensure_material(call, given)?;
        let (key, mut set) = self.primary(call, given)?;
        if key.external {
            return Err(unsupported(
                "doze-cloud does not replicate a multi-Region key with imported material: make the primary with Origin AWS_KMS.",
            ));
        }
        if set.regions().contains(&region) {
            // Recorded (test_kms.py::test_multi_region_replica), for a region that holds a replica; the primary's own region (memory).
            return Err(ApiError::modeled(
                "AlreadyExistsException",
                "You can create only one replica of each primary key in each AWS Region.",
            ));
        }
        set.replicas.push(region.clone());
        let tags: BTreeMap<String, String> = v
            .get(Replicate::TAGS)
            .into_iter()
            .flatten()
            .map(|t| {
                let k = t.get(Tag::TAG_KEY).unwrap_or_default().to_owned();
                (k, t.get(Tag::TAG_VALUE).unwrap_or_default().to_owned())
            })
            .collect();
        let account = call.caller.account_id.clone();
        let mut replica = key.clone();
        replica.arn = format!("arn:aws:kms:{region}:{account}:key/{}", key.id);
        replica.description = v.get(Replicate::DESCRIPTION).unwrap_or_default().to_owned();
        replica.policy = Some(
            v.get(Replicate::POLICY)
                .map_or_else(|| default_policy(&account), str::to_owned),
        );
        replica.tags = tags;
        replica.state = State::Enabled;
        replica.created_ms = self.now_ms();
        replica.grants = Vec::new();
        let seed = Seed {
            materials: self.open_materials(&key)?,
            key: replica,
            account,
            set: set.clone(),
        };
        // The primary adds the region once the replica is there and says so: a replica that could not be made leaves no trace.
        self.fanout = Some(Fanout {
            create: Some((region.clone(), Box::new(seed))),
            here: Some((key.id.clone(), region, vec![set.primary.clone()])),
            ..Fanout::default()
        });
        // The replica's region answers the call.
        empty()
    }

    pub(crate) fn update_primary_region(&mut self, call: &Call) -> Reply {
        let v = request::<UpdatePrimary>(call)?;
        let (key, set) = self.primary(call, v.get(UpdatePrimary::KEY_ID).unwrap_or_default())?;
        let next = v.get(UpdatePrimary::PRIMARY_REGION).unwrap_or_default();
        if !set.replicas.iter().any(|r| r == next) {
            // Recorded (test_kms.py::test_update_primary_region): AWS names the key by its id.
            return Err(crate::core::validation(format!(
                "{} does not have a replica key in the specified Region.",
                key.id
            )));
        }
        let change = Change::Primary(next.to_owned());
        let mut new = set.clone();
        new.apply(change.clone());
        self.sets.insert(key.id.clone(), new);
        self.fanout = Some(Fanout {
            sets: vec![(key.id.clone(), change, set.replicas)],
            ..Fanout::default()
        });
        empty()
    }

    /// Makes the replica a seed describes; answers as `ReplicateKey`.
    pub(crate) fn make_replica(&mut self, seed: Seed) -> Reply {
        let Seed {
            mut key,
            materials,
            account,
            set,
        } = seed;
        if let Some(there) = self.keys.get(&key.id) {
            // The primary asked because its set does not name this region. A replica that is here and in use was made by a
            // call that stopped before the primary heard of it: it says so now, and the primary's list is put right.
            if there.state != State::PendingDeletion {
                self.fanout = Some(Fanout {
                    here: Some((
                        key.id.clone(),
                        region_of(&there.arn).to_owned(),
                        vec![set.primary.clone()],
                    )),
                    ..Fanout::default()
                });
                self.joining.insert(key.id.clone(), Vec::new());
            }
            // (memory)
            return Err(ApiError::modeled(
                "AlreadyExistsException",
                format!("{} already exists.", key.arn),
            ));
        }
        key.materials = self.seal_materials(materials)?;
        self.joining.insert(key.id.clone(), Vec::new());
        self.sets.insert(key.id.clone(), set.clone());
        self.keys.insert(key.id.clone(), key.clone());
        let region = region_of(&key.arn).to_owned();
        reply::<Replicated>(|o| {
            o.put_object(Replicated::REPLICA_KEY_METADATA, |m| {
                creating(m, &key, &account, &region, Some(&set));
            });
            if let Some(p) = &key.policy {
                o.put(Replicated::REPLICA_POLICY, p);
            }
            o.put_list(Replicated::REPLICA_TAGS, |l| {
                for (k, v) in &key.tags {
                    l.push(|t| {
                        t.put(Tag::TAG_KEY, k);
                        t.put(Tag::TAG_VALUE, v);
                    });
                }
            });
        })
    }

    fn seal_materials(&self, materials: Vec<Open>) -> Result<Vec<Material>, ApiError> {
        materials
            .into_iter()
            .map(|m| {
                let sealed = if m.plain.is_empty() {
                    Vec::new()
                } else {
                    self.sealer
                        .seal(&m.plain)
                        .ok_or_else(|| ApiError::internal("no randomness"))?
                };
                Ok(Material {
                    id: m.id,
                    sealed,
                    created_ms: m.created_ms,
                    retired_by: m.retired_by,
                    retired_ms: m.retired_ms,
                })
            })
            .collect()
    }

    /// Applies a change to the set of `id`, if this region has the key.
    ///
    /// The whole set and the single changes are sent by different calls' tasks, so a region that has just joined can be told
    /// of a later change (another replica made at the same moment) before it is handed the whole set, which was read before
    /// that change. The whole set must not undo it: the changes taken since the region joined are laid over the set again.
    pub(crate) fn take_set(&mut self, id: &str, change: Change) {
        let Some(mut set) = self.keys.get(id).and_then(|k| self.set_of(k)) else {
            return;
        };
        match change {
            Change::Whole(whole) => {
                set = whole;
                for since in self.joining.remove(id).unwrap_or_default() {
                    set.apply(since);
                }
            }
            change => {
                if let Some(since) = self.joining.get_mut(id)
                    && since.len() < MOST_SINCE
                {
                    since.push(change.clone());
                }
                set.apply(change);
            }
        }
        self.sets.insert(id.to_owned(), set);
    }

    /// What `key` shares with the other regions of its set, as it is here now.
    fn shared(&self, key: &Key) -> Result<Shared, ApiError> {
        Ok(Shared {
            materials: self.open_materials(key)?,
            rotation_enabled: key.rotation_enabled,
            rotation_days: key.rotation_days,
            next_rotation_ms: key.next_rotation_ms,
        })
    }

    /// Takes what the key shares from a region that holds it, if this region has the key.
    pub(crate) fn take_shared(&mut self, id: &str, shared: Shared) -> Reply {
        if self.keys.get(id).is_none() {
            return empty();
        }
        let sealed = self.seal_materials(shared.materials)?;
        if let Some(key) = self.keys.get_mut(id) {
            key.materials = sealed;
            key.rotation_enabled = shared.rotation_enabled;
            key.rotation_days = shared.rotation_days;
            key.next_rotation_ms = shared.next_rotation_ms;
        }
        empty()
    }

    /// After a rotation of `id`, or a change to its rotation setting: what it shares goes to its replicas.
    pub(crate) fn spread_shared(&mut self, id: &str) -> Result<(), ApiError> {
        let Some(key) = self.keys.get(id) else {
            return Ok(());
        };
        let Some(set) = self.set_of(key).filter(|s| !s.replicas.is_empty()) else {
            return Ok(());
        };
        let shared = self.shared(key)?;
        self.fanout = Some(Fanout {
            shared: Some((id.to_owned(), shared, set.replicas)),
            ..Fanout::default()
        });
        Ok(())
    }

    /// `region` says it holds `id` (a new replica, or one whose deletion was cancelled). A region that stayed in the set adds it,
    /// tells the others, and hands it the set and what the key shares as they are now. A region whose own key is pending
    /// deletion was away too and refuses: what it holds may be as old.
    pub(crate) fn welcome(&mut self, id: &str, region: &str) -> Reply {
        let away = || ApiError::internal("this region does not hold the key's set");
        let key = self
            .keys
            .get(id)
            .filter(|k| k.state != State::PendingDeletion)
            .ok_or_else(away)?;
        let mut set = self.set_of(key).ok_or_else(away)?;
        let here = region_of(&key.arn).to_owned();
        let shared = self.shared(key)?;
        set.apply(Change::Join(region.to_owned()));
        let others: Vec<String> = set
            .regions()
            .into_iter()
            .filter(|r| *r != here && r != region)
            .collect();
        self.sets.insert(id.to_owned(), set.clone());
        self.fanout = Some(Fanout {
            sets: vec![
                (id.to_owned(), Change::Join(region.to_owned()), others),
                (id.to_owned(), Change::Whole(set), vec![region.to_owned()]),
            ],
            shared: Some((id.to_owned(), shared, vec![region.to_owned()])),
            ..Fanout::default()
        });
        empty()
    }

    /// Rotation is a shared property of a multi-Region key: it is set, and done, on the primary. The words are recorded for
    /// `RotateKeyOnDemand` (test_kms.py::test_multi_region_replica) and follow the same form for the other operations (memory).
    pub(crate) fn not_on_replica(&self, id: &str, operation: &str) -> Result<(), ApiError> {
        match self.keys.get(id) {
            Some(key) if self.is_replica(key) => Err(unsupported(format!(
                "{} is a multi-region replica key which is not valid for {operation}.",
                key.arn
            ))),
            _ => Ok(()),
        }
    }

    /// A primary key with replicas is not scheduled for deletion here (see the module's departures).
    pub(crate) fn before_deletion(&self, call: &Call, id: &str) -> Result<(), ApiError> {
        let Some(key) = self.keys.get(id) else {
            return Ok(());
        };
        match self.set_of(key) {
            Some(set) if set.primary == call.caller.region && !set.replicas.is_empty() => {
                Err(unsupported(format!(
                    "{} is a multi-Region primary key with replicas in {}. doze-cloud does not keep a primary in PendingReplicaDeletion: schedule its replicas for deletion first, or make another Region primary (UpdatePrimaryRegion).",
                    key.arn,
                    set.replicas.join(", ")
                )))
            }
            _ => Ok(()),
        }
    }

    /// A replica scheduled for deletion leaves its set (`present`: false), and one whose deletion is cancelled comes back.
    ///
    /// While it is away no region tells it anything, so its own copy of the set goes stale: leaving, it only says so to the
    /// others; coming back, it asks a region that stayed (`welcome`) and takes the set from it.
    pub(crate) fn replica_membership(&mut self, id: &str, region: &str, present: bool) {
        let Some(key) = self.keys.get(id) else {
            return;
        };
        let Some(set) = self.set_of(key).filter(|s| s.primary != region) else {
            return;
        };
        let mut others = set.regions();
        others.retain(|r| r != region);
        // Away, nothing is taken; back, what is taken counts from now.
        self.joining.remove(id);
        if present {
            self.joining.insert(id.to_owned(), Vec::new());
        }
        self.fanout = Some(if present {
            Fanout {
                here: Some((id.to_owned(), region.to_owned(), others)),
                ..Fanout::default()
            }
        } else {
            Fanout {
                sets: vec![(id.to_owned(), Change::Leave(region.to_owned()), others)],
                ..Fanout::default()
            }
        });
    }
}

impl Core {
    /// Work another region of a multi-Region key hands this one.
    pub(crate) fn region_work(&mut self, ask: Ask) -> Answer {
        let mut reply = aws_wire::handler::empty();
        match ask {
            Ask::Replica(seed) => reply = self.make_replica(*seed),
            Ask::Set(id, change) => self.take_set(&id, change),
            Ask::Shared(id, shared) => reply = self.take_shared(&id, *shared),
            Ask::Here(id, region) => reply = self.welcome(&id, &region),
            Ask::Call(_) | Ask::Again(..) | Ask::Used(..) | Ask::Data(_) => {}
        }
        let durable = match self.flush() {
            Ok(ack) => ack,
            Err(e) => {
                reply = Err(ApiError::internal(format!("could not save: {e}")));
                None
            }
        };
        Answer {
            // A refused replica may still leave work: the list of a primary that did not know of it (`make_replica`).
            fanout: self.fanout.take(),
            reply,
            durable,
            next: None,
        }
    }
}
