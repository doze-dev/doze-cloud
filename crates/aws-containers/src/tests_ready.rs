//! `ready`: the engine's own image first, then this server's registry as an archive, then a pull, against the fake engine and the
//! fake registry.

use std::sync::Arc;

use crate::fake::{FakeEngine, FakeImage, FakeRegistry};
use crate::{Docker, Engine, Images, Ready, Unready, ready};

const ECR: &str = "123456789012.dkr.ecr.us-east-1.amazonaws.com/";

fn image(arch: &str) -> FakeImage {
    FakeImage {
        arch: arch.into(),
        entrypoint: vec!["/bin/true".into()],
    }
}

#[tokio::test]
async fn an_image_of_the_registry_is_loaded_into_the_engine_for_the_platform_asked_or_the_engines()
{
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    let e: Arc<dyn Engine> = Arc::new(Docker::connect(fake.socket()).await.unwrap());
    let reg = FakeRegistry::new(ECR);
    let app = format!("{ECR}app:1");
    reg.push(&app, image("arm64"));
    let images: Arc<dyn Images> = reg.clone();
    let archive = dir.path().join("load").join("a.tar");

    let got = ready(e.as_ref(), Some(&images), &app, None, &archive).await;
    assert_eq!(got, Ok(Ready::Loaded(app.clone())));
    assert!(fake.has_image(&app), "the engine has it now");
    assert!(!archive.exists(), "the archive is removed once loaded");
    let engine_platform = crate::engine_platform(&e.about().arch);
    assert_eq!(reg.asked(), vec![format!("{app} {engine_platform}")]);

    let again = ready(
        e.as_ref(),
        Some(&images),
        &app,
        Some("linux/amd64"),
        &archive,
    )
    .await;
    assert!(
        matches!(again, Ok(Ready::Had(_))),
        "the second time it is the engine's: {again:?}"
    );
    assert_eq!(reg.asked().len(), 1, "the registry is not asked again");

    let other = format!("{ECR}other:1");
    reg.push(&other, image("amd64"));
    let got = ready(
        e.as_ref(),
        Some(&images),
        &other,
        Some("linux/amd64"),
        &archive,
    )
    .await;
    assert_eq!(got, Ok(Ready::Loaded(other.clone())));
    assert_eq!(reg.asked().last(), Some(&format!("{other} linux/amd64")));
}

#[tokio::test]
async fn one_the_registry_owns_and_does_not_hold_is_not_pushed_and_never_pulled() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    let e: Arc<dyn Engine> = Arc::new(Docker::connect(fake.socket()).await.unwrap());
    let images: Arc<dyn Images> = FakeRegistry::new(ECR);
    let missing = format!("{ECR}missing:1");
    fake.add_pullable(&missing, image("arm64"));
    let got = ready(
        e.as_ref(),
        Some(&images),
        &missing,
        None,
        &dir.path().join("a.tar"),
    )
    .await;
    assert_eq!(got, Err(Unready::NotPushed));
    assert!(
        !fake.requests().iter().any(|r| r.contains("/images/create")),
        "no pull: {:?}",
        fake.requests()
    );
}

#[tokio::test]
async fn any_other_image_is_pulled_and_the_engines_own_wins() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    let e: Arc<dyn Engine> = Arc::new(Docker::connect(fake.socket()).await.unwrap());
    let reg = FakeRegistry::new(ECR);
    let images: Arc<dyn Images> = reg.clone();
    let archive = dir.path().join("a.tar");

    fake.add_pullable("public.ecr.aws/lambda/provided:al2023", image("arm64"));
    let got = ready(
        e.as_ref(),
        Some(&images),
        "public.ecr.aws/lambda/provided:al2023",
        None,
        &archive,
    )
    .await;
    assert_eq!(got, Ok(Ready::Pulled));

    let built = format!("{ECR}built:1");
    fake.add_image(&built, image("arm64"));
    reg.push(&built, image("arm64"));
    let got = ready(e.as_ref(), Some(&images), &built, None, &archive).await;
    assert!(
        matches!(got, Ok(Ready::Had(_))),
        "a locally built image wins: {got:?}"
    );
    assert!(reg.asked().is_empty(), "{:?}", reg.asked());

    let none = ready(e.as_ref(), None, "nobody/nothing:1", None, &archive).await;
    assert!(matches!(none, Err(Unready::Pull(_))), "{none:?}");
}
