//! Making secrets and their versions: `CreateSecret`, `PutSecretValue`, `UpdateSecret`.

use aws_model_secrets_manager::keys::{
    CreateSecretRequest as Create, CreateSecretResponse as Created, PutSecretValueRequest as Put,
    PutSecretValueResponse as Stored, Tag, UpdateSecretRequest as Update,
    UpdateSecretResponse as Updated,
};
use aws_wire::ApiError;
use aws_wire::handler::{reply, request};
use aws_wire::service::{Call, Reply};

use crate::core::{Core, invalid_parameter, invalid_request};
use crate::model::{CURRENT, DEPRECATED_KEPT_MS, MAX_VERSIONS, PREVIOUS, Secret, Version};

const MAX_TAGS: usize = 50;
const NAME_RULE: &str = "Invalid name. Must be a valid name containing alphanumeric characters, or any of the following: -/_+=.@!";

/// A value as given: its bytes, and whether it came as `SecretBinary`.
pub(crate) struct Value(pub(crate) Vec<u8>, pub(crate) bool);

/// The value a request carries. One or the other, never both (recorded 2026-11-09).
pub(crate) fn value_of(
    string: Option<&str>,
    binary: Option<&[u8]>,
) -> Result<Option<Value>, ApiError> {
    match (string, binary) {
        (Some(_), Some(_)) => Err(invalid_parameter(
            "You can't specify both a binary secret value and a string secret value in the same secret.",
        )),
        (Some(s), None) => Ok(Some(Value(s.as_bytes().to_vec(), false))),
        (None, Some(b)) => Ok(Some(Value(b.to_vec(), true))),
        (None, None) => Ok(None),
    }
}

fn check_name(name: &str) -> Result<(), ApiError> {
    let ok = (1..=512).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_+=.@!-".contains(&b));
    if ok {
        Ok(())
    } else {
        Err(ApiError::modeled("ValidationException", NAME_RULE))
    }
}

/// A version ready to be added: its id, and its sealed value (none when the caller asked again for a version that exists).
pub(crate) struct Prepared {
    pub(crate) id: String,
    pub(crate) sealed: Option<Vec<u8>>,
}

/// Adds the prepared version of `value` to `secret`. It gets `stages` (or `AWSCURRENT`); a stage lives on one version, so it
/// leaves the one that had it, and a version that loses `AWSCURRENT` to the new one becomes `AWSPREVIOUS`. Returns the version id.
pub(crate) fn add_version(
    secret: &mut Secret,
    prepared: Prepared,
    binary: bool,
    stages: Option<Vec<String>>,
    now: i64,
) -> String {
    let Prepared { id, sealed } = prepared;
    let Some(sealed) = sealed else {
        return id;
    };
    let stages: crate::model::Stages = stages.map_or_else(
        || crate::model::Stages::of(CURRENT),
        |s| s.into_iter().collect(),
    );
    let displaced = if stages.contains(CURRENT) {
        secret.staged(CURRENT).map(|(id, _)| id.to_owned())
    } else {
        None
    };
    for version in secret.versions.values_mut() {
        version.stages.retain(|s| !stages.contains(s));
    }
    if let Some(old) = displaced.as_deref() {
        for version in secret.versions.values_mut() {
            version.stages.remove(PREVIOUS);
        }
        if let Some(v) = secret.versions.get_mut(old) {
            v.stages.insert(PREVIOUS.to_owned());
        }
    }
    secret.versions.insert(
        id.clone(),
        Version {
            sealed,
            binary,
            stages,
            created_ms: now,
            accessed_day_ms: None,
        },
    );
    prune(secret, now);
    secret.changed_ms = now;
    id
}

/// Whether a version may go: no label, and a day old.
fn is_removable(v: &Version, now: i64) -> bool {
    v.stages.is_empty() && now - v.created_ms >= DEPRECATED_KEPT_MS
}

/// Refuses a version for which there is no room: 100 versions is a secret's quota (Secrets Manager User Guide, "Quotas"), and the one
/// who makes more than are removed "will reach the quota for secret versions" (`PutSecretValue`). A secret is one record, written whole
/// at each change. By the clock itself: this removes nothing, and [`prune`] takes the old ones once the clock is believed.
pub(crate) fn check_room(secret: &Secret, now: i64) -> Result<(), ApiError> {
    let staying = |v: &&Version| !is_removable(v, now);
    if secret.versions.values().filter(staying).count() < MAX_VERSIONS {
        return Ok(());
    }
    // (memory)
    Err(ApiError::modeled(
        "LimitExceededException",
        format!(
            "You've reached the quota of {MAX_VERSIONS} versions for this secret. A version without a staging label is removed 24 hours after it was created."
        ),
    ))
}

/// Drops the oldest versions with no label past the most a secret keeps, and of those only the ones a day old: Secrets Manager
/// "removes deprecated versions when there are more than 100" and "doesn't remove versions created less than 24 hours ago".
pub(crate) fn prune(secret: &mut Secret, now: i64) {
    let now = aws_core::expiry::by(now);
    while secret.versions.len() > MAX_VERSIONS {
        let oldest = secret
            .versions
            .iter()
            .filter(|(_, v)| is_removable(v, now))
            .min_by_key(|(_, v)| v.created_ms)
            .map(|(id, _)| id.clone());
        match oldest {
            Some(id) => secret.versions.remove(&id),
            None => break,
        };
    }
}

impl Core {
    /// Decides the id of a new version of `secret` (the caller's token, or a new one) and seals the value under the secret's key. The
    /// same token with the same value is the version already there; the same token with another value is refused.
    pub(crate) async fn prepare_version(
        &self,
        call: &Call,
        secret: &Secret,
        token: Option<&str>,
        value: &Value,
    ) -> Result<Prepared, ApiError> {
        let id = match token {
            Some(t) => t.to_owned(),
            None => aws_seal::random::uuid_v4()?,
        };
        // A rotation's pending version (no value yet) is filled by the first value put under its token.
        if let Some(same) = secret
            .versions
            .get(&id)
            .filter(|v| crate::rotate::has_value(v))
        {
            let before = self
                .kms_open(&call.caller, secret, &id, &same.sealed)
                .await?;
            if before == value.0 && same.binary == value.1 {
                return Ok(Prepared { id, sealed: None });
            }
            return Err(ApiError::modeled(
                "ResourceExistsException",
                format!(
                    "You can't use ClientRequestToken {id} because that value is already in use for a version of secret {}.",
                    secret.arn
                ),
            ));
        }
        if !secret.versions.contains_key(&id) {
            check_room(secret, self.now_ms())?;
        }
        let sealed = self.kms_seal(&call.caller, secret, &id, &value.0).await?;
        Ok(Prepared {
            id,
            sealed: Some(sealed),
        })
    }

    /// Whether a new secret may take `name`.
    fn name_is_free(&self, name: &str) -> Result<(), ApiError> {
        let Some(existing) = self.secrets.get(name) else {
            return Ok(());
        };
        Err(if existing.deleted_ms.is_some() {
            // (memory)
            invalid_request(
                "You can't create this secret because a secret with this name is already scheduled for deletion.",
            )
        } else {
            ApiError::modeled(
                "ResourceExistsException",
                format!("The operation failed because the secret {name} already exists."),
            )
        })
    }

    pub(crate) async fn create_secret(&mut self, call: &Call) -> Reply {
        let v = request::<Create>(call)?;
        let name = v.get(Create::NAME).unwrap_or_default();
        check_name(name)?;
        let value = value_of(v.get(Create::SECRET_STRING), v.get(Create::SECRET_BINARY))?;
        self.name_is_free(name)?;
        let tags: Vec<(String, String)> = v
            .get(Create::TAGS)
            .map(|t| {
                t.map(|t| {
                    (
                        t.get(Tag::KEY).unwrap_or_default().to_owned(),
                        t.get(Tag::VALUE).unwrap_or_default().to_owned(),
                    )
                })
                .collect()
            })
            .unwrap_or_default();
        if tags.len() > MAX_TAGS {
            return Err(invalid_parameter("The request has too many tags."));
        }
        let now = self.now_ms();
        let suffix = aws_seal::random::alphanumeric(6)?;
        let mut secret = Secret {
            name: name.to_owned(),
            arn: format!(
                "arn:aws:secretsmanager:{}:{}:secret:{name}-{suffix}",
                call.caller.region, call.caller.account_id
            ),
            description: v.get(Create::DESCRIPTION).map(str::to_owned),
            kms_key_id: v.get(Create::KMS_KEY_ID).map(str::to_owned),
            kind: v.get(Create::TYPE).map(str::to_owned),
            tags: tags.into_iter().collect(),
            created_ms: now,
            changed_ms: now,
            accessed_day_ms: None,
            deleted_ms: None,
            purge_ms: None,
            versions: std::collections::BTreeMap::new(),
            policy: None,
        };
        let version = match &value {
            Some(value) => {
                let prepared = self
                    .prepare_version(call, &secret, v.get(Create::CLIENT_REQUEST_TOKEN), value)
                    .await?;
                Some(add_version(&mut secret, prepared, value.1, None, now))
            }
            None => None,
        };
        let replicas = self.created_replicas(
            call,
            name,
            v.get(Create::ADD_REPLICA_REGIONS),
            v.get(Create::FORCE_OVERWRITE_REPLICA_SECRET),
        )?;
        let arn = secret.arn.clone();
        self.secrets.insert(name.to_owned(), secret);
        reply::<Created>(|o| {
            o.put(Created::ARN, &arn);
            o.put(Created::NAME, name);
            if let Some(id) = &version {
                o.put(Created::VERSION_ID, id);
            }
            crate::replication::put_statuses(o, Created::REPLICATION_STATUS, &replicas);
        })
    }

    pub(crate) async fn put_secret_value(&mut self, call: &Call) -> Reply {
        let v = request::<Put>(call)?;
        let name = self.locate_live(v.get(Put::SECRET_ID).unwrap_or_default())?;
        let value = value_of(v.get(Put::SECRET_STRING), v.get(Put::SECRET_BINARY))?
            // (memory)
            .ok_or_else(|| {
                invalid_request("You must provide either SecretString or SecretBinary.")
            })?;
        let stages: Option<Vec<String>> = v
            .get(Put::VERSION_STAGES)
            .map(|s| s.map(str::to_owned).collect());
        let now = self.now_ms();
        let current = self.secrets.get(&name).ok_or_else(crate::core::not_found)?;
        let prepared = self
            .prepare_version(call, current, v.get(Put::CLIENT_REQUEST_TOKEN), &value)
            .await?;
        let secret = self
            .secrets
            .get_mut(&name)
            .ok_or_else(crate::core::not_found)?;
        let id = add_version(secret, prepared, value.1, stages, now);
        let (arn, shown) = (
            secret.arn.clone(),
            secret
                .versions
                .get(&id)
                .map(|x| x.stages.clone())
                .unwrap_or_default(),
        );
        if shown.contains(crate::model::CURRENT) {
            // A rotation function may put its new value straight to `AWSCURRENT` under the rotation's token: that completes
            // the rotation as moving the label does.
            self.note_stage_moved(&name, crate::model::CURRENT, Some(&id));
            self.note_manual_rotation(&name);
        }
        reply::<Stored>(|o| {
            o.put(Stored::ARN, &arn);
            o.put(Stored::NAME, &name);
            o.put(Stored::VERSION_ID, &id);
            o.put_list(Stored::VERSION_STAGES, |l| {
                for s in &shown {
                    l.push(s);
                }
            });
        })
    }

    pub(crate) async fn update_secret(&mut self, call: &Call) -> Reply {
        let v = request::<Update>(call)?;
        let name = self.locate_live(v.get(Update::SECRET_ID).unwrap_or_default())?;
        let value = value_of(v.get(Update::SECRET_STRING), v.get(Update::SECRET_BINARY))?;
        let now = self.now_ms();
        // Changed on a copy, so a refusal from KMS leaves the secret as it was.
        let mut draft = self
            .secrets
            .get(&name)
            .ok_or_else(crate::core::not_found)?
            .clone();
        if let Some(d) = v.get(Update::DESCRIPTION) {
            draft.description = Some(d.to_owned());
        }
        if let Some(k) = v.get(Update::KMS_KEY_ID) {
            draft.kms_key_id = Some(k.to_owned());
        }
        if let Some(t) = v.get(Update::TYPE) {
            draft.kind = Some(t.to_owned());
        }
        draft.changed_ms = now;
        let version = match &value {
            Some(value) => {
                let prepared = self
                    .prepare_version(call, &draft, v.get(Update::CLIENT_REQUEST_TOKEN), value)
                    .await?;
                Some(add_version(&mut draft, prepared, value.1, None, now))
            }
            None => None,
        };
        let arn = draft.arn.clone();
        self.secrets.insert(name.clone(), draft);
        if version.is_some() {
            self.note_manual_rotation(&name);
        }
        reply::<Updated>(|o| {
            o.put(Updated::ARN, &arn);
            o.put(Updated::NAME, &name);
            if let Some(id) = &version {
                o.put(Updated::VERSION_ID, id);
            }
        })
    }
}
