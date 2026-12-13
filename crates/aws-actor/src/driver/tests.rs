//! The driver's region loops over a service that answers its data questions from a file of one line per region.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use aws_wire::storage::{Emptied, File, Prune, StorageError};
use doze_runtime::{Ctx, Service, SystemClock, Tasks};

use crate::{DataAsk, DataCall, DataReply, Driver};

const FILE: &str = "kept";

/// A region that keeps one file, made when it opens, whose length is what it holds.
struct Kept {
    path: std::path::PathBuf,
}

enum Req {
    Open,
    Data(Box<DataCall>),
}

impl Service for Kept {
    type Request = Req;
    type Response = ();
    type Error = std::io::Error;

    async fn open(ctx: &Ctx, _name: &'static str) -> Result<Self, Self::Error> {
        std::fs::create_dir_all(&ctx.dir)?;
        let path = ctx.dir.join(FILE);
        std::fs::write(&path, "twelve bytes")?;
        Ok(Self { path })
    }

    async fn handle(&mut self, req: Req) {
        let Req::Data(call) = req else { return };
        let bytes = std::fs::metadata(&self.path).map_or(0, |m| m.len());
        let reply = match call.ask {
            DataAsk::Usage if call.region == "eu-west-2" => {
                DataReply::Usage(Err("the file is unreadable".to_owned()))
            }
            DataAsk::Usage => DataReply::Usage(Ok((
                Vec::new(),
                File {
                    region: call.region.clone(),
                    bytes,
                    reclaimable: 0,
                },
            ))),
            DataAsk::Empty { prune, .. } => DataReply::Emptied(Ok(Emptied {
                items: 1,
                bytes,
                freed: u64::from(!prune.dry_run),
            })),
            DataAsk::Reset { dry_run } => DataReply::Emptied(Ok(Emptied {
                items: 1,
                bytes,
                freed: u64::from(!dry_run),
            })),
            DataAsk::Compact => DataReply::Compacted(Ok(bytes)),
        };
        // WHY: a test that stopped waiting has failed already.
        drop(call.reply.send(reply));
    }
}

/// A fresh data directory, removed when dropped.
struct Dir(std::path::PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}

fn dir() -> Dir {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    Dir(std::env::temp_dir().join(format!("aws-actor-driver-{}-{n}", std::process::id())))
}

fn ctx(dir: &Dir) -> Arc<Ctx> {
    Arc::new(Ctx {
        dir: dir.0.clone(),
        idle: std::time::Duration::from_secs(300),
        tasks: Tasks::new(),
        clock: Arc::new(SystemClock),
        ext: None,
    })
}

async fn open(driver: &Driver<Kept>, region: &str) {
    driver.ask(region, Req::Open).await.unwrap();
}

#[tokio::test]
async fn a_service_with_nothing_on_disk_holds_nothing_and_opens_no_actor() {
    let d = dir();
    let driver = Driver::<Kept>::keyed("kept", ctx(&d), "us-east-1");
    assert!(driver.regions().is_empty());
    assert_eq!(
        driver.usage("Kept", Req::Data).await.unwrap().files.len(),
        0
    );
    assert_eq!(
        driver.reset("Kept", Req::Data, false).await.unwrap(),
        Emptied::default()
    );
    assert_eq!(driver.compact("Kept", Req::Data).await.unwrap(), 0);
    let empty = driver
        .empty("Kept", Req::Data, ("us-east-1", "a", &Prune::default()))
        .await;
    assert_eq!(empty, Err(StorageError::NotFound));
    assert!(!d.0.exists(), "asking about data made no file");
}

#[tokio::test]
async fn each_region_on_disk_is_asked_and_the_answers_added_up() {
    let d = dir();
    let driver = Driver::<Kept>::keyed("kept", ctx(&d), "us-east-1");
    open(&driver, "us-east-1").await;
    open(&driver, "eu-west-1").await;
    assert_eq!(driver.regions(), ["us-east-1", "eu-west-1"]);
    let usage = driver.usage("Kept", Req::Data).await.unwrap();
    let regions: Vec<&str> = usage.files.iter().map(|f| f.region.as_str()).collect();
    assert_eq!(regions, ["us-east-1", "eu-west-1"]);
    let reset = driver.reset("Kept", Req::Data, false).await.unwrap();
    assert_eq!((reset.items, reset.bytes, reset.freed), (2, 24, 2));
    assert_eq!(driver.compact("Kept", Req::Data).await.unwrap(), 24);
    let emptied = driver
        .empty("Kept", Req::Data, ("eu-west-1", "a", &Prune::default()))
        .await;
    assert_eq!(emptied.map(|e| e.items), Ok(1));
    let elsewhere = driver
        .empty("Kept", Req::Data, ("ap-south-1", "a", &Prune::default()))
        .await;
    assert_eq!(
        elsewhere,
        Err(StorageError::NotFound),
        "a region with nothing on disk"
    );
}

#[tokio::test]
async fn a_failure_names_the_service_and_its_region() {
    let d = dir();
    let driver = Driver::<Kept>::keyed("kept", ctx(&d), "us-east-1");
    open(&driver, "eu-west-2").await;
    let failed = driver.usage("Kept", Req::Data).await.unwrap_err();
    assert_eq!(failed, "Kept in eu-west-2: the file is unreadable");
}

#[tokio::test]
async fn a_data_question_the_service_does_not_answer_says_so() {
    let d = dir();
    let driver = Driver::<Kept>::keyed("kept", ctx(&d), "us-east-1")
        .send_data(Box::new(|_, _| Box::pin(std::future::ready(false))));
    open(&driver, "us-east-1").await;
    assert_eq!(
        driver.compact("Kept", Req::Data).await.unwrap_err(),
        "Kept in us-east-1 did not answer"
    );
}

#[tokio::test]
async fn one_actor_holds_data_once_it_has_its_file_and_is_named_without_a_region() {
    let d = dir();
    let driver = Driver::<Kept>::one("kept", ctx(&d), FILE);
    assert!(driver.regions().is_empty() && !driver.holds(""));
    let empty = driver
        .empty("Kept", Req::Data, ("us-east-1", "a", &Prune::default()))
        .await;
    assert_eq!(empty, Err(StorageError::NotFound));
    open(&driver, "").await;
    assert_eq!(driver.regions(), [""]);
    assert!(driver.holds("eu-west-1"), "one actor serves every region");
    let usage = driver.usage("Kept", Req::Data).await.unwrap();
    assert_eq!(usage.files.len(), 1);
    let silent = Driver::<Kept>::one("kept", ctx(&d), FILE)
        .send_data(Box::new(|_, _| Box::pin(std::future::ready(false))));
    assert_eq!(
        silent.reset("Kept", Req::Data, true).await.unwrap_err(),
        "Kept did not answer"
    );
}
