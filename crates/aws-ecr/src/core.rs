//! The state an ECR region owns (repositories and image records), the dispatch from an operation to the code that does it, and
//! the questions the registry's data plane asks before and after it touches the content store.
//!
//! The actor never touches the content store itself: what a call means for it comes back as [`Effect`]s, carried out by the
//! service once the records are on disk (`lib.rs`), off the actor and off the runtime's thread.

use std::path::Path;
use std::sync::Arc;

use aws_model_ecr::Operation;
use aws_peers::{Mode, Peers};
use aws_wire::ApiError;
use aws_wire::input::In;
use aws_wire::service::Call;
use doze_runtime::{Clock, Ctx};
use doze_store::records::Records;
use doze_store::{Ack, Db, StoreError};
use serde_json::Value;

use crate::errors::not_built;
use crate::model::{Image, Repo};
use crate::settings::Setting;

pub(crate) const FILE: &str = "ecr.redb";
const REPOS: &str = "repositories";
const IMAGES: &str = "images";
const SETTINGS: &str = "settings";
/// The version of every record here. A change of a record's shape is a new version with a branch that reads the old one.
const VERSION: u8 = 1;
/// How often the lifecycle policies are applied without a push to prompt them (for `sinceImagePushed` rules).
const SWEEP_MS: i64 = 10 * 60 * 1000;

/// A manifest that reached the content store, for the actor to record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pushed {
    pub(crate) account: String,
    pub(crate) repo: String,
    pub(crate) tag: Option<String>,
    pub(crate) digest: String,
    pub(crate) media_type: String,
    pub(crate) manifest: String,
}

/// What the actor is asked.
#[derive(Debug)]
pub(crate) enum Request {
    /// A call from the wire (or the peer bus).
    Call(Box<Call>),
    /// The data plane: may a manifest be pushed to `repo` under `tag`? Refused when the repository does not exist or the tag is
    /// immutable and names another image.
    Admit {
        account: String,
        repo: String,
        tag: Option<String>,
        digest: String,
    },
    /// The data plane: does `repo` exist?
    Exists { account: String, repo: String },
    /// A manifest is in the content store: record it (and apply the repository's lifecycle policy).
    Pushed(Box<Pushed>),
    /// The data plane deleted a manifest (by digest) or a tag.
    Removed {
        account: String,
        repo: String,
        reference: String,
    },
    /// The data plane served a manifest.
    Pulled {
        account: String,
        repo: String,
        reference: String,
    },
    /// The data plane's catalog: the account's repository names.
    Catalog { account: String },
    /// Every image's `[account, repository, digest]`: what a collection of the content store must keep.
    Live,
    /// From `doze-cloud aws data`.
    Data(Box<aws_actor::DataCall>),
}

/// What the content store must do after a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Make the repository in the content store (refused pushes otherwise).
    Create { account: String, repo: String },
    /// Push a manifest (`PutImage`); the answer waits for it, and the image is recorded by a [`Request::Pushed`] after.
    Push(Box<Pushed>),
    /// A `PutImage` that would move an immutable tag: refused with `refusal`, unless its layers are not there, which ECR says
    /// first.
    Immutable { push: Box<Pushed>, refusal: String },
    /// Remove a manifest and every tag on it.
    Delete {
        account: String,
        repo: String,
        digest: String,
    },
    /// Remove everything the region's content store holds (a reset).
    Wipe,
    /// Remove one tag.
    Untag {
        account: String,
        repo: String,
        tag: String,
    },
}

/// What the actor answers.
#[derive(Debug)]
pub(crate) struct Answer {
    /// The operation's output as JSON (`null` for none).
    pub(crate) reply: Result<Value, ApiError>,
    pub(crate) durable: Option<Ack>,
    pub(crate) effects: Vec<Effect>,
}

/// All of ECR in one region.
#[derive(Debug)]
pub(crate) struct Core {
    pub(crate) repos: Records<Repo>,
    pub(crate) images: Records<Image>,
    pub(crate) settings: Records<Setting>,
    pub(crate) db: Option<Db>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) peers: Option<Arc<Peers>>,
    pub(crate) tokens: Arc<crate::token::Tokens>,
    /// What the current request asks of the content store.
    pub(crate) effects: Vec<Effect>,
    /// The lifecycle previews, by repository key (kept in memory, as AWS keeps them for a while).
    pub(crate) previews: std::collections::HashMap<String, crate::lifecycle::Preview>,
    last_sweep_ms: i64,
}

/// The operations this service runs. Every other is held (accepted and stored) or refused by name before its request is read.
pub(crate) fn built(op: Operation) -> bool {
    use Operation as O;
    matches!(
        op,
        O::CreateRepository
            | O::DescribeRepositories
            | O::DeleteRepository
            | O::PutImageTagMutability
            | O::PutImageScanningConfiguration
            | O::SetRepositoryPolicy
            | O::GetRepositoryPolicy
            | O::DeleteRepositoryPolicy
            | O::TagResource
            | O::UntagResource
            | O::ListTagsForResource
            | O::DescribeImages
            | O::ListImages
            | O::BatchGetImage
            | O::BatchDeleteImage
            | O::PutImage
            | O::GetAuthorizationToken
            | O::PutLifecyclePolicy
            | O::GetLifecyclePolicy
            | O::DeleteLifecyclePolicy
            | O::StartLifecyclePolicyPreview
            | O::GetLifecyclePolicyPreview
            | O::DescribeImageScanFindings
            | O::DescribeImageReplicationStatus
    ) || crate::settings::serves(op)
}

impl doze_runtime::Service for Core {
    type Request = Request;
    type Response = Answer;
    type Error = StoreError;

    async fn open(ctx: &Ctx, _name: &'static str) -> Result<Self, StoreError> {
        let mut core = Self::open_in(
            &ctx.dir,
            Arc::clone(&ctx.clock),
            peers_of(ctx),
            tokens_of(ctx),
        )?;
        core.take_held_settings(&ctx.dir);
        Ok(core)
    }

    async fn handle(&mut self, req: Request) -> Answer {
        self.sweep();
        let mut reply = match req {
            Request::Call(call) => self.serve(&call).await,
            Request::Data(asked) => {
                let aws_actor::DataCall { region, ask, reply } = *asked;
                if reply.send(self.data(&region, ask).await).is_err() {
                    // WHY: the person stopped waiting; what was asked was done all the same.
                }
                Ok(Value::Null)
            }
            other => self.plane(other),
        };
        let durable = match self.flush() {
            Ok(ack) => ack,
            Err(e) => {
                reply = Err(ApiError::internal(format!("could not save: {e}")));
                None
            }
        };
        Answer {
            reply,
            durable,
            effects: std::mem::take(&mut self.effects),
        }
    }

    async fn close(self) {
        if let Some(db) = self.db {
            db.close();
        }
    }
}

impl Core {
    pub(crate) fn open_in(
        dir: &Path,
        clock: Arc<dyn Clock>,
        peers: Option<Arc<Peers>>,
        tokens: Arc<crate::token::Tokens>,
    ) -> Result<Self, StoreError> {
        let db = Db::open(dir, FILE, &[REPOS, IMAGES, SETTINGS])?;
        let read = db.read()?;
        let records = (
            Records::load(REPOS, "repository", VERSION, &read)?,
            Records::load(IMAGES, "image", VERSION, &read)?,
            // Added after 0.3.13: a file made before then has no such table.
            Records::load_or_new(SETTINGS, "setting", VERSION, &read)?,
        );
        drop(read);
        Ok(Self::with(clock, records, (peers, tokens), Some(db)))
    }

    fn with(
        clock: Arc<dyn Clock>,
        (repos, images, settings): (Records<Repo>, Records<Image>, Records<Setting>),
        (peers, tokens): (Option<Arc<Peers>>, Arc<crate::token::Tokens>),
        db: Option<Db>,
    ) -> Self {
        Self {
            repos,
            images,
            settings,
            db,
            last_sweep_ms: clock.now_ms(),
            clock,
            peers,
            tokens,
            effects: Vec::new(),
            previews: std::collections::HashMap::new(),
        }
    }

    pub(crate) fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    /// Applies every lifecycle policy, at most every [`SWEEP_MS`].
    fn sweep(&mut self) {
        let now = self.now_ms();
        if now.saturating_sub(self.last_sweep_ms) < SWEEP_MS {
            return;
        }
        self.last_sweep_ms = now;
        let keys: Vec<String> = self
            .repos
            .iter()
            .filter(|(_, r)| r.lifecycle.is_some())
            .map(|(k, _)| k.to_owned())
            .collect();
        for key in keys {
            self.apply_lifecycle(&key);
        }
    }

    /// Asks the authorizer, then runs the call.
    async fn serve(&mut self, call: &Call) -> Result<Value, ApiError> {
        if let Some(peers) = self.peers.clone()
            && peers.mode() != Mode::Off
            && let Err(refusal) = peers.authorize(&call.caller, self.needs(call)).await
        {
            return Err(refusal);
        }
        let Some(op) = Operation::from_index(call.op).filter(|op| built(*op)) else {
            return Err(not_built());
        };
        if op == Operation::CreateRepository {
            self.kms_key_exists(call).await?;
        }
        self.run(op, &In::of(&aws_model_ecr::tables::TABLES, call))
    }

    /// Sends what the last call changed to the writer; the [`Ack`] resolves when it is on disk.
    pub(crate) fn flush(&mut self) -> Result<Option<Ack>, StoreError> {
        let changes = vec![
            self.repos.stage()?,
            self.images.stage()?,
            self.settings.stage()?,
        ];
        Ok(self.db.as_ref().and_then(|db| db.submit(changes)))
    }

    fn run(&mut self, op: Operation, r: &In<'_>) -> Result<Value, ApiError> {
        use Operation as O;
        match op {
            O::CreateRepository => self.create_repository(r),
            O::DescribeRepositories => self.describe_repositories(r),
            O::DeleteRepository => self.delete_repository(r),
            O::PutImageTagMutability => self.put_mutability(r),
            O::PutImageScanningConfiguration => self.put_scanning(r),
            O::SetRepositoryPolicy | O::GetRepositoryPolicy | O::DeleteRepositoryPolicy => {
                self.repository_policy(op, r)
            }
            O::TagResource => self.tag_resource(r),
            O::UntagResource => self.untag_resource(r),
            O::ListTagsForResource => self.list_tags(r),
            O::DescribeImages => self.describe_images(r),
            O::ListImages => self.list_images(r),
            O::BatchGetImage => self.batch_get_image(r),
            O::BatchDeleteImage => self.batch_delete_image(r),
            O::PutImage => self.put_image(r),
            O::GetAuthorizationToken => self.authorization_token(r),
            O::PutLifecyclePolicy | O::GetLifecyclePolicy | O::DeleteLifecyclePolicy => {
                self.lifecycle_policy(op, r)
            }
            O::StartLifecyclePolicyPreview => self.start_preview(r),
            O::GetLifecyclePolicyPreview => self.get_preview(r),
            O::DescribeImageScanFindings => self.describe_scan_findings(r),
            O::DescribeImageReplicationStatus => self.describe_replication_status(r),
            settings => self.registry_settings(settings, r),
        }
    }
}

/// The bus the host handed this service, if it did.
fn peers_of(ctx: &Ctx) -> Option<Arc<Peers>> {
    ctx.ext
        .as_ref()
        .and_then(|e| Arc::clone(e).downcast::<Peers>().ok())
}

/// The service's own directory, of which `dir` is the home region's or a region's below it.
pub(crate) fn home_of(dir: &Path) -> &Path {
    match dir.parent() {
        Some(regions) if regions.file_name().is_some_and(|p| p == "regions") => {
            regions.parent().unwrap_or(dir)
        }
        _ => dir,
    }
}

/// The token key lives in the service's own directory, the same for every region.
fn tokens_of(ctx: &Ctx) -> Arc<crate::token::Tokens> {
    let file = home_of(&ctx.dir).join(crate::TOKEN_FILE);
    Arc::new(crate::token::Tokens::new(file))
}
