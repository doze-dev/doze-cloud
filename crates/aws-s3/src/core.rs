//! The state a region's S3 owns, the dispatch from an operation to the code that does it, and what happens around every call:
//! authorize, run, commit what changed, answer only once it is on disk.

use std::collections::HashSet;
use std::sync::Arc;

use aws_model_s3::Operation;
use aws_peers::{Mode, Peers};
use aws_wire::ApiError;
use aws_wire::input::In;
use doze_fs::fs::{Fs, RealFs};
use doze_runtime::{Clock, Ctx};
use doze_store::records::{Changes, Records};
use doze_store::{Db, StoreError};

use crate::answer::{Answer, Out};
use crate::ask::{Ask, Staged};
use crate::blob::Blobs;
use crate::model::{Bucket, Lock, PartRec, Upload};
use serde_json::json;

pub(crate) const FILE: &str = "s3.redb";
pub(crate) const BUCKETS: &str = "buckets";
pub(crate) const UPLOADS: &str = "uploads";
pub(crate) const PARTS: &str = "parts";
pub(crate) const VERSIONS: &str = "versions";
/// The version of every record here. A change of a record's shape is a new version with a branch that reads the old one.
pub(crate) const VERSION: u8 = 1;
/// The record version of a row of the versions table: 2 added the Object Lock state, 3 the access control list, 4 the restore of an
/// archived version; 1, 2 and 3 are still read.
pub(crate) const ROW_VERSION: u8 = 4;
/// The Object Lock settings an upload in progress was started with (only uploads that named some have a row).
pub(crate) const UPLOAD_LOCKS: &str = "upload_locks";
/// The access control list an upload in progress was started with (only uploads that named one, on a bucket with ACLs enabled).
pub(crate) const UPLOAD_ACLS: &str = "upload_acls";
/// Present while the service is open: finding it at start means the last run did not close.
const RUNNING: &str = "running";

/// What a call is asked before it is done: the checks before a body is read, or the plan of a copy.
enum Before {
    Gate,
    Plan,
}

/// The rows of the versions table a call changed.
#[derive(Debug, Default)]
pub(crate) struct Batch {
    pub(crate) puts: Vec<(String, Vec<u8>)>,
    pub(crate) deletes: Vec<String>,
}

/// All of one region's S3. Owned by one task, so no operation needs a lock.
#[derive(Debug)]
pub(crate) struct Core {
    /// Its own rest, for a save it waits for itself (`aws-actor`); none when opened outside the service (tests).
    pub(crate) reopen: Option<aws_actor::Reopen>,
    pub(crate) buckets: Records<Bucket>,
    pub(crate) uploads: Records<Upload>,
    pub(crate) parts: Records<PartRec>,
    /// By upload row: the Object Lock settings the upload was started with.
    pub(crate) upload_locks: Records<Lock>,
    /// By upload row: the access control list the upload was started with.
    pub(crate) upload_acls: Records<Vec<crate::acl::Grant>>,
    pub(crate) batch: Batch,
    pub(crate) db: Db,
    pub(crate) blobs: Blobs<RealFs>,
    pub(crate) peers: Option<Arc<Peers>>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) dir: std::path::PathBuf,
    /// Blobs to remove once the rows that referred to them are committed.
    pub(crate) doomed: Vec<String>,
    /// Events the call in hand noted, delivered once its changes are on disk.
    pub(crate) events: Vec<crate::events::Event>,
    /// Who called last: the account and region the janitor acts in, since it has no request of its own.
    pub(crate) last_caller: Option<aws_wire::service::Caller>,
}

/// The operations this service runs. The others are refused by name (501, `X-Doze-Not-Built`) before their request is read: archive storage classes and restores, S3 Select, torrents, directory buckets and Express,
/// metadata tables and annotations, access points and the rest of what has no local meaning.
pub(crate) fn built(op: Operation) -> bool {
    use Operation as O;
    matches!(
        op,
        O::CreateBucket
            | O::DeleteBucket
            | O::HeadBucket
            | O::ListBuckets
            | O::GetBucketLocation
            | O::PutObject
            | O::GetObject
            | O::HeadObject
            | O::DeleteObject
            | O::DeleteObjects
            | O::CopyObject
            | O::ListObjects
            | O::ListObjectsV2
            | O::ListObjectVersions
            | O::GetObjectAttributes
            | O::RestoreObject
            | O::GetObjectTagging
            | O::PutObjectTagging
            | O::DeleteObjectTagging
            | O::GetBucketTagging
            | O::PutBucketTagging
            | O::DeleteBucketTagging
            | O::CreateMultipartUpload
            | O::UploadPart
            | O::UploadPartCopy
            | O::CompleteMultipartUpload
            | O::AbortMultipartUpload
            | O::ListParts
            | O::ListMultipartUploads
            | O::GetBucketVersioning
            | O::PutBucketVersioning
            | O::GetObjectRetention
            | O::PutObjectRetention
            | O::GetObjectLegalHold
            | O::PutObjectLegalHold
            | O::GetBucketPolicyStatus
            | O::GetBucketAcl
            | O::PutBucketAcl
            | O::GetObjectAcl
            | O::PutObjectAcl
    ) || crate::config::kind_of(op).is_some()
        || crate::idconfig::is_id_config(op)
}

impl doze_runtime::Service for Core {
    type Request = Ask;
    type Response = Answer;
    type Error = StoreError;

    async fn open(ctx: &Ctx, _name: &'static str) -> Result<Self, StoreError> {
        let mut core = Self::open_in(
            &ctx.dir,
            Arc::clone(&ctx.clock),
            ctx.ext
                .as_ref()
                .and_then(|e| Arc::clone(e).downcast::<Peers>().ok()),
        )?;
        core.reopen = Some(aws_actor::Reopen::new(ctx, "s3", aws_core::regions::HOME));
        Ok(core)
    }

    async fn handle(&mut self, ask: Ask) -> Answer {
        let (call, staged, before) = match ask {
            Ask::Gate(call) => (call, None, Some(Before::Gate)),
            Ask::Plan(call) => (call, None, Some(Before::Plan)),
            Ask::Call(call, staged) => (call, staged, None),
            Ask::Sweep => {
                let done = self.sweep_lifecycle().await;
                self.sync_marker();
                let result =
                    Out::json(json!({"Actions": done, "Armed": self.has_lifecycle_rules()}));
                return self.commit(result).await;
            }
            // Reads that change nothing and are asked without a request of their own.
            Ask::Configs(bucket) => return self.configs(&bucket),
            Ask::Data(asked) => return self.data_asked(*asked).await,
            Ask::Tags(asked) => {
                if let Some(peers) = self.peers.as_ref().filter(|p| p.mode() != Mode::Off) {
                    let anonymous = asked.caller.is_anonymous();
                    let need = asked.need().with_policy(self.resource_policy(
                        anonymous,
                        &asked.bucket,
                        None,
                    ));
                    peers
                        .authorize(&asked.caller, vec![need])
                        .await
                        .map_err(s3_refusal)?;
                }
                let result = self.tags_of(*asked);
                return self.commit(result).await;
            }
            Ask::Website(bucket, key) => {
                self.authorize_page(&bucket, &key).await?;
                return self.website(&bucket, &key);
            }
        };
        self.last_caller = Some(call.caller.clone());
        let req = In::of(&aws_model_s3::tables::TABLES, &call);
        self.authorize(&req).await?;
        match before {
            Some(Before::Gate) => return self.gate(&req),
            Some(Before::Plan)
                if Operation::from_index(call.op) == Some(Operation::UploadPartCopy) =>
            {
                return self.plan_part_copy(&req);
            }
            Some(Before::Plan) => return self.plan_copy_object(&req),
            None => {}
        }
        let result = self.dispatch(&req, staged).await;
        self.commit(result).await
    }

    async fn close(self) {
        self.blobs.fs().remove_file(&self.dir.join(RUNNING)).ok();
        self.db.close();
    }
}

impl Core {
    pub(crate) fn open_in(
        dir: &std::path::Path,
        clock: Arc<dyn Clock>,
        peers: Option<Arc<Peers>>,
    ) -> Result<Self, StoreError> {
        let db = Db::open(
            dir,
            FILE,
            &[BUCKETS, UPLOADS, PARTS, VERSIONS, UPLOAD_LOCKS, UPLOAD_ACLS],
        )?;
        let read = db.read()?;
        let buckets = Records::load(BUCKETS, "bucket", VERSION, &read)?;
        let uploads = Records::load(UPLOADS, "upload", VERSION, &read)?;
        let parts = Records::load(PARTS, "part", VERSION, &read)?;
        let upload_locks = Records::load(UPLOAD_LOCKS, "upload lock", VERSION, &read)?;
        let upload_acls = Records::load(UPLOAD_ACLS, "upload acl", VERSION, &read)?;
        drop(read);
        let blobs = Blobs::new(RealFs, dir);
        let core = Self {
            reopen: None,
            buckets,
            uploads,
            parts,
            upload_locks,
            upload_acls,
            batch: Batch::default(),
            db,
            blobs,
            peers,
            clock,
            dir: dir.to_path_buf(),
            doomed: Vec::new(),
            events: Vec::new(),
            last_caller: None,
        };
        core.start_up();
        Ok(core)
    }

    /// Sweeps what an earlier run left: staging files always, and after an unclean stop the blobs nothing refers to. The blobs are
    /// swept only when every version could be read: a table or a row this build cannot read means "not known", never "nothing".
    ///
    /// The marker names the process that left it. One left by this process means the region's actor ended without closing while
    /// the process went on, and uploads may be in flight: their blobs are named and not yet referred to, so no blob is swept.
    fn start_up(&self) {
        let marker = self.dir.join(RUNNING);
        let left_by = std::fs::read(&marker).ok();
        let ours = left_by.as_deref() == Some(self.blobs.run().as_bytes());
        let unclean = left_by.is_some() && !ours;
        let live = if unclean { self.live_blobs() } else { None };
        if unclean && live.is_none() {
            tracing::warn!(
                dir = %self.dir.display(),
                "s3: the versions could not all be read after an unclean stop, so no blob is swept"
            );
        }
        let swept = self.blobs.sweep(live.as_ref());
        if swept.files > 0 {
            tracing::info!(
                dir = %self.dir.display(),
                files = swept.files,
                bytes = swept.bytes,
                "s3: swept what an earlier run left behind"
            );
        }
        // WHY: without the marker every start would sweep everything; a marker that cannot be written only costs a sweep next
        // time, or (left without this process's name) one this process could have skipped.
        std::fs::write(&marker, self.blobs.run()).ok();
    }

    /// Every blob a version or an upload part refers to, or nothing when the versions could not all be read: a row written by a
    /// newer build does not decode here, and its blobs are still somebody's bytes.
    fn live_blobs(&self) -> Option<HashSet<String>> {
        let mut live: HashSet<String> = self.parts.iter().map(|(_, p)| p.blob.clone()).collect();
        let mut unread = false;
        let scanned = self.db.scan(VERSIONS, "", |_, bytes| {
            match crate::store::decode_version(bytes) {
                Ok(v) => live.extend(v.segs.into_iter().map(|s| s.blob)),
                Err(_) => unread = true,
            }
            !unread
        });
        (scanned.is_ok() && !unread).then_some(live)
    }

    /// Leaves or removes the marker that tells a restart this region has lifecycle rules.
    pub(crate) fn sync_marker(&self) {
        let marker = self.dir.join(crate::janitor::MARKER);
        // WHY: a marker that cannot be written only means the janitor is not armed by a restart; the next lifecycle put arms it.
        if self.has_lifecycle_rules() {
            RealFs.open_or_create(&marker).ok();
        } else {
            RealFs.remove_file(&marker).ok();
        }
    }

    pub(crate) fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    /// Asks the authorizer, when there is one and it is switched on.
    async fn authorize(&self, req: &In<'_>) -> Result<(), ApiError> {
        let Some(peers) = self.peers.as_ref().filter(|p| p.mode() != Mode::Off) else {
            return Ok(());
        };
        peers
            .authorize(req.caller(), self.needs(req))
            .await
            .map_err(s3_refusal)
    }

    /// A website page is asked for by anyone: AWS serves it only when the object is public (a bucket policy granting `s3:GetObject`
    /// to `*`, or a public ACL), so the anonymous principal is asked for the page's object.
    async fn authorize_page(&self, bucket: &str, key: &str) -> Result<(), ApiError> {
        let Some(peers) = self.peers.as_ref().filter(|p| p.mode() != Mode::Off) else {
            return Ok(());
        };
        let page = self.page_key(bucket, key);
        let caller = aws_wire::service::Caller {
            access_key_id: aws_wire::service::Caller::ANONYMOUS.to_owned(),
            account_id: self
                .last_caller
                .as_ref()
                .map(|c| c.account_id.clone())
                .unwrap_or_default(),
            region: String::new(),
            endpoint: String::new(),
            service: None,
            session_token: None,
        };
        let need = aws_peers::Need::new("s3:GetObject", format!("arn:aws:s3:::{bucket}/{page}"))
            .with_policy(self.resource_policy(true, bucket, Some((&page, None))));
        peers
            .authorize(&caller, vec![need])
            .await
            .map_err(s3_refusal)
    }

    /// Writes what the call changed and waits until it is on disk; a call that failed changes nothing.
    async fn commit(&mut self, result: Answer) -> Answer {
        let doomed = std::mem::take(&mut self.doomed);
        if result.is_err() {
            self.rollback();
            return result;
        }
        let flushed = self.flush();
        aws_actor::Reopen::saved(self.reopen.as_ref(), flushed)
            .await
            .map_err(|e| ApiError::internal(format!("could not save: {e}")))?;
        for blob in doomed {
            self.blobs.remove(&blob);
        }
        self.deliver().await;
        result
    }

    /// Forgets the changes of a call that failed.
    fn rollback(&mut self) {
        self.batch = Batch::default();
        self.doomed.clear();
        self.events.clear();
        // WHY: the records noted their changes as they were made; staging them and dropping the rows is how they forget. A record
        // changed in memory by a call that then failed is rewritten from disk at the next start; failing calls change nothing
        // before their last step by construction (they check, then change).
        self.buckets.stage().ok();
        self.uploads.stage().ok();
        self.parts.stage().ok();
        self.upload_locks.stage().ok();
        self.upload_acls.stage().ok();
    }

    pub(crate) fn flush(&mut self) -> Result<Option<doze_store::Ack>, StoreError> {
        let batch = std::mem::take(&mut self.batch);
        let changes = vec![
            self.buckets.stage()?,
            self.uploads.stage()?,
            self.parts.stage()?,
            self.upload_locks.stage()?,
            self.upload_acls.stage()?,
            Changes::of_rows(VERSIONS, batch.puts, batch.deletes),
        ];
        Ok(self.db.submit(changes))
    }

    /// Every operation of the model is either run here or refused by name.
    async fn dispatch(&mut self, req: &In<'_>, staged: Option<Staged>) -> Answer {
        use Operation as O;
        let Some(op) = Operation::from_index(req.call().op).filter(|op| built(*op)) else {
            return Err(ApiError::new(
                501,
                "NotImplemented",
                "This operation is not built in doze-cloud.",
            ));
        };
        match op {
            O::CreateBucket => self.create_bucket(req),
            O::DeleteBucket => self.delete_bucket(req),
            O::HeadBucket => self.head_bucket(req),
            O::ListBuckets => self.list_buckets(req),
            O::GetBucketLocation => self.get_bucket_location(req),
            O::PutObject => self.put_object(req, staged).await,
            O::GetObject | O::HeadObject => self.get_object(req, op == O::HeadObject),
            O::DeleteObject => self.delete_object(req),
            O::DeleteObjects => self.delete_objects(req),
            O::CopyObject => self.copy_object(req, staged),
            O::ListObjects | O::ListObjectsV2 => self.list_objects(req, op == O::ListObjectsV2),
            O::ListObjectVersions => self.list_object_versions(req),
            O::GetObjectAttributes => self.get_object_attributes(req),
            O::RestoreObject => self.restore_object(req),
            O::GetObjectTagging | O::GetBucketTagging => {
                self.get_tagging(req, op == O::GetBucketTagging)
            }
            O::PutObjectTagging | O::PutBucketTagging => {
                self.put_tagging(req, op == O::PutBucketTagging)
            }
            O::DeleteObjectTagging | O::DeleteBucketTagging => {
                self.delete_tagging(req, op == O::DeleteBucketTagging)
            }
            O::GetBucketVersioning => self.get_versioning(req),
            O::PutBucketVersioning => self.put_versioning(req),
            O::GetObjectRetention => self.get_retention(req),
            O::PutObjectRetention => self.put_retention(req),
            O::GetObjectLegalHold => self.get_legal_hold(req),
            O::PutObjectLegalHold => self.put_legal_hold(req),
            O::GetBucketPolicyStatus => self.get_policy_status(req),
            O::GetBucketAcl => self.get_bucket_acl(req),
            O::PutBucketAcl => self.put_bucket_acl(req),
            O::GetObjectAcl => self.get_object_acl(req),
            O::PutObjectAcl => self.put_object_acl(req),
            O::CreateMultipartUpload => self.create_upload(req),
            O::UploadPart => self.upload_part(req, staged),
            O::UploadPartCopy => self.upload_part_copy(req, staged),
            O::CompleteMultipartUpload => self.complete_upload(req),
            O::AbortMultipartUpload => self.abort_upload(req),
            O::ListParts => self.list_parts(req),
            O::ListMultipartUploads => self.list_uploads(req),
            other if crate::idconfig::is_id_config(other) => self.id_config(req, other),
            other => self.configuration(req, other).await,
        }
    }

    /// The checks that come before a body is read: the bucket is there, and the ACL the upload asks for is one it may have.
    fn gate(&self, req: &In<'_>) -> Answer {
        self.bucket(req.s("Bucket"))?;
        self.object_write_acl(req)?;
        Out::empty()
    }

    pub(crate) fn bucket_of(&self, name: &str) -> Option<&Bucket> {
        self.buckets.get(name)
    }

    pub(crate) fn bucket(&self, name: &str) -> Result<&Bucket, ApiError> {
        self.buckets
            .get(name)
            .ok_or_else(|| crate::errors::no_such_bucket(name))
    }
}

/// S3 calls a refusal `AccessDenied`, always with 403; the authorizer words it for the Coral services, which call it
/// `AccessDeniedException` (400).
fn s3_refusal(mut e: ApiError) -> ApiError {
    if e.code == "AccessDeniedException" {
        e.code = "AccessDenied".into();
        e.status = 403;
    }
    e
}
