//! S3: buckets, objects, versions, multipart uploads, tags and the bucket configurations, as a state machine behind a lazy actor per
//! region. Object bytes are blobs on disk written crash-safely and streamed in and out; metadata is in one redb file.
//!
//! Buckets are kept apart by region like every other service here (a bucket belongs to the region its creating request was signed
//! for; the home region is `us-east-1`), so the same bucket name can exist in two regions, which AWS's global namespace forbids.
//!
//! A browser is served too: CORS preflights and response headers from the bucket's CORS rules, and a bucket's website (index and
//! error documents) at its website host or `/_aws/s3-website/<bucket>/` (`web.rs`).
//!
//! ACLs follow Object Ownership as AWS has since April 2023 (`acl.rs`): disabled on a new bucket, kept and weighed once enabled.
//!
//! Operations that have no meaning on one machine (S3 Select, directory buckets, metadata tables) are kept and flagged, or refused,
//! by the gateway.

mod acl;
mod answer;
mod ask;
mod attrs;
mod authz;
mod blob;
mod buckets;
mod checksum;
mod complete;
mod config;
mod control;
mod copy;
mod core;
mod cors;
mod data;
mod delete;
mod download;
mod elsewhere;
mod errors;
mod eventbridge;
mod events;
mod get;
mod grants;
mod idconfig;
mod janitor;
mod lifecycle;
mod lifecycle_check;
mod list;
#[cfg(test)]
mod list_tests;
mod listv;
mod lock;
mod model;
mod mplist;
mod multipart;
mod notify;
mod public;
mod put;
mod receive;
mod regions;
mod restore;
mod storage;
mod store;
#[cfg(test)]
mod sweep_tests;
mod tagging;
mod timeutil;
mod usage;
mod validate;
mod versioning;
mod web;
mod website;

use std::path::PathBuf;
use std::sync::Arc;

use aws_model_s3::Operation;
use aws_model_s3::meta::META;
use aws_model_s3::tables::TABLES;
use aws_schema::json::Violation;
use aws_wire::ApiError;
use aws_wire::input::In;
use aws_wire::rest::{RestReply, RestService, Upload};
use aws_wire::service::{BoxFuture, Call, Reply, Service, Web, WebReply, WebRequest};
use doze_fs::fs::RealFs;
use doze_runtime::{Clock, Ctx, Tasks};

use crate::answer::Answer;
use crate::ask::Ask;
use crate::blob::Blobs;
/// Whether `name` is a bucket name S3 accepts: the rule `CreateBucket` holds a name to, for a caller (doze.hcl's check) that wants
/// to refuse a bad one before anything is made.
pub use crate::buckets::valid_name as valid_bucket_name;
use crate::checksum::Algo;
use crate::core::Core;
use crate::janitor::Janitor;
use crate::receive::{Declared, receive};

/// The S3 service. Nothing runs until the first request, except that a region left with lifecycle rules arms the janitor.
#[derive(Debug)]
pub struct S3 {
    inner: Arc<Inner>,
}

#[derive(Debug)]
pub(crate) struct Inner {
    /// One actor per region.
    driver: aws_actor::Driver<Core>,
    dir: PathBuf,
    pub(crate) janitor: Janitor,
    tasks: Tasks,
    clock: Arc<dyn Clock>,
}

/// What a lifecycle sweep did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Swept {
    /// How many objects, versions and uploads the rules acted on.
    pub actions: usize,
    /// Whether any rule is left in the region (the janitor keeps visiting while one is).
    pub armed: bool,
}

impl S3 {
    /// Registers S3. `ctx` says where its files live and how it reads the time.
    #[must_use]
    pub fn new(ctx: Arc<Ctx>) -> Self {
        let inner = Arc::new(Inner {
            dir: ctx.dir.clone(),
            tasks: ctx.tasks.clone(),
            clock: Arc::clone(&ctx.clock),
            janitor: Janitor::default(),
            driver: aws_actor::Driver::keyed("s3", ctx, aws_core::regions::HOME),
        });
        for region in janitor::armed_regions(&inner.dir) {
            inner.arm(&region);
        }
        Self { inner }
    }

    /// Applies the lifecycle rules of `region` now, as the janitor does at midnight. For tests, and for a developer who does not
    /// want to wait a day.
    ///
    /// # Errors
    /// The region's service could not be reached.
    pub async fn sweep_now(&self, region: &str) -> Result<Swept, ApiError> {
        self.inner.sweep_now(region).await
    }
}

impl Inner {
    /// Arms the janitor for `region`, starting its task if it is not running.
    fn arm(self: &Arc<Self>, region: &str) {
        if self.janitor.arm(region) {
            if tokio::runtime::Handle::try_current().is_err() {
                self.janitor.disarm_all();
                return;
            }
            let (me, tasks, clock) = (
                Arc::clone(self),
                self.tasks.clone(),
                Arc::clone(&self.clock),
            );
            self.tasks.spawn(janitor::run(me, tasks, clock));
        }
    }

    pub(crate) async fn sweep_now(&self, region: &str) -> Result<Swept, ApiError> {
        let out = self.ask(region, Ask::Sweep).await?;
        Ok(Swept {
            actions: out
                .json
                .get("Actions")
                .and_then(serde_json::Value::as_u64)
                .map_or(0, |n| usize::try_from(n).unwrap_or(0)),
            armed: out
                .json
                .get("Armed")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        })
    }

    /// Asks the actor of the region the call was signed for.
    async fn ask(&self, region: &str, ask: Ask) -> Answer {
        self.driver.ask(region, ask).await?.1
    }

    /// The blobs of a region, for writing a body before the actor is asked to keep it.
    fn blobs(&self, region: &str) -> Blobs<RealFs> {
        let dir = if region == aws_core::regions::HOME {
            self.dir.clone()
        } else {
            self.dir.join("regions").join(region)
        };
        Blobs::new(RealFs, &dir)
    }

    async fn run(
        self: &Arc<Self>,
        call: Call,
        upload: Option<Box<dyn Upload>>,
    ) -> Result<RestReply, ApiError> {
        let region = call.caller.region.clone();
        let op = Operation::from_index(call.op);
        let answer = match (op, upload) {
            (Some(Operation::PutObject | Operation::UploadPart), Some(mut upload)) => {
                self.stream_in(&region, call, upload.as_mut()).await
            }
            (Some(Operation::CopyObject | Operation::UploadPartCopy), _) => {
                self.copy_in(&region, call).await
            }
            (_, _) => self.ask(&region, Ask::Call(call, None)).await,
        };
        let answer = match answer {
            Err(e) if e.code == "NoSuchBucket" => return Err(self.hint_regions(&region, e).await),
            other => other?,
        };
        if op == Some(Operation::PutBucketLifecycleConfiguration) {
            self.arm(&region);
        }
        Ok(RestReply {
            json: answer.json,
            status: answer.status,
            body: answer.body.map(download::stream),
        })
    }

    /// An operation that takes a body: the actor first checks the caller and the bucket, then the body is written and summed
    /// without the actor, then the actor keeps it.
    async fn stream_in(&self, region: &str, call: Call, upload: &mut dyn Upload) -> Answer {
        self.ask(region, Ask::Gate(call.duplicate())).await?;
        let mut declared = Declared::of(
            &In::of(&aws_model_s3::tables::TABLES, &call),
            upload.sha256().as_deref(),
        );
        // A part's CRC64NVME gives the whole object its checksum when the upload is completed.
        if Operation::from_index(call.op) == Some(Operation::UploadPart)
            && !declared.want.contains(&Algo::Crc64Nvme)
        {
            declared.want.push(Algo::Crc64Nvme);
        }
        let body = receive(&self.blobs(region), upload, &declared).await?;
        let staged = receive::publish(self.blobs(region), body).await?;
        self.keep(region, call, staged).await
    }

    /// A copy: the actor checks it and answers what to read, the bytes are copied outside the actor by one blocking job, then the
    /// actor keeps them.
    async fn copy_in(&self, region: &str, call: Call) -> Answer {
        let planned = self.ask(region, Ask::Plan(call.duplicate())).await?;
        let algo = planned
            .json
            .get("Algo")
            .and_then(serde_json::Value::as_str)
            .and_then(Algo::parse)
            .unwrap_or(Algo::Crc64Nvme);
        let source = planned.json.get("Seq").and_then(serde_json::Value::as_u64);
        let slices = planned.body.unwrap_or_default();
        let mut staged = copy::copy_blob(self.blobs(region), slices, vec![algo]).await?;
        staged.source = source;
        self.keep(region, call, staged).await
    }

    /// Asks the actor to keep a blob made outside it. One it refuses (the bucket went, a condition failed: a 4xx, which comes before
    /// anything refers to the blob) is removed; after a 5xx it is left, in case a record already names it. If none does, the
    /// sweep after an unclean stop removes it; after an orderly stop no sweep runs and it stays on disk.
    async fn keep(&self, region: &str, call: Call, staged: crate::ask::Staged) -> Answer {
        let blob = staged.blob.clone();
        let kept = self.ask(region, Ask::Call(call, Some(staged))).await;
        if let Err(e) = &kept
            && e.status < 500
        {
            receive::unkept(self.blobs(region), blob).await;
        }
        kept
    }
}

impl Service for S3 {
    fn meta(&self) -> &'static aws_schema::meta::ServiceMeta {
        &META
    }

    fn tables(&self) -> &'static aws_schema::tables::Tables {
        &TABLES
    }

    fn serves(&self, op: u32) -> bool {
        Operation::from_index(op).is_some_and(core::built)
    }

    /// A call from a peer (no stream): the same operations without a body.
    fn call(&self, call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(async move {
            Err(ApiError::new(
                501,
                "NotImplemented",
                format!("{} is served over HTTP only.", call.id),
            ))
        })
    }

    fn only_kept(&self, call: &Call) -> Option<String> {
        matches!(
            Operation::from_index(call.op),
            Some(Operation::PutBucketReplication | Operation::GetBucketReplication)
        )
        .then(|| "no object is copied to another bucket".to_owned())
    }

    fn rest(&self) -> Option<&dyn RestService> {
        Some(self)
    }

    fn web(&self) -> Option<&dyn Web> {
        Some(self)
    }

    fn storage(&self) -> Option<&dyn aws_wire::storage::Storage> {
        Some(self)
    }

    /// The AWS CLI's downloads send `x-amz-checksum-mode: enabled`; S3 takes it in any case (the model's one value is `ENABLED`).
    fn case_blind_headers(&self) -> &'static [&'static str] {
        &["x-amz-checksum-mode"]
    }

    /// S3 words a request that breaks the model's rules as `InvalidArgument`.
    fn invalid(&self, violation: &Violation) -> ApiError {
        let member = |ix: u32| TABLES.member(ix).map_or("", |m| m.name);
        match violation {
            Violation::Missing { member: m, .. } => ApiError::new(
                400,
                "InvalidRequest",
                format!("Missing required parameter {}.", member(*m)),
            ),
            Violation::Syntax { .. } | Violation::TooDeep => errors::malformed_xml(),
            // A value outside an enum inside the XML body fails the schema (recorded 2026-11-15: a lifecycle rule's `Status`).
            Violation::Enum { member: m, .. } if TABLES.member(*m).is_some_and(|x| x.bind == 0) => {
                errors::malformed_xml()
            }
            other => ApiError::new(
                400,
                "InvalidArgument",
                match other {
                    Violation::Length { member: m, .. }
                    | Violation::Range { member: m, .. }
                    | Violation::Pattern { member: m, .. }
                    | Violation::Enum { member: m, .. }
                    | Violation::Type { member: m, .. } => {
                        format!("Invalid value for {}.", member(*m))
                    }
                    _ => "The request is not valid.".to_owned(),
                },
            ),
        }
    }
}

impl RestService for S3 {
    fn call_rest(
        &self,
        call: Call,
        upload: Option<Box<dyn Upload>>,
    ) -> BoxFuture<'_, Result<RestReply, ApiError>> {
        Box::pin(self.inner.run(call, upload))
    }

    fn cors<'a>(
        &'a self,
        region: &'a str,
        bucket: &'a str,
        origin: &'a str,
        method: &'a str,
    ) -> BoxFuture<'a, Vec<(String, String)>> {
        Box::pin(self.inner.cors_headers(region, bucket, origin, method))
    }
}

impl Web for S3 {
    fn owns(&self, host: &str, path: &str) -> bool {
        web::owns(host, path)
    }

    fn owns_preflight(&self, _host: &str, path: &str) -> bool {
        web::owns_preflight(path)
    }

    fn signing_name(&self, _host: &str, path: &str) -> Option<&'static str> {
        control::owns(path).then_some("s3")
    }

    fn serve(&self, request: WebRequest) -> BoxFuture<'_, WebReply> {
        Box::pin(self.inner.serve_web(request))
    }
}

#[cfg(test)]
mod tests;
