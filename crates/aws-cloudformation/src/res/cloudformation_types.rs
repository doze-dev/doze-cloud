//! The types CloudFormation makes itself, with nothing to call: nested stacks (`AWS::CloudFormation::Stack`), custom resources,
//! `AWS::CDK::Metadata` and wait condition handles and conditions.

use serde_json::Value;

use super::supported_types::natively_made;
use super::{Done, Made, Rc};
use crate::model::Res;

pub(super) async fn create(rc: &Rc, p: &Value) -> Done {
    match rc.ty.as_str() {
        "AWS::CloudFormation::Stack" => crate::nested::create(rc, p).await,
        t if crate::custom::is_custom(t) => crate::custom::create(rc, p).await,
        "AWS::CDK::Metadata" => Ok(Made::new(
            aws_seal::random::uuid_v4().map_err(|e| e.to_string())?,
        )),
        "AWS::CloudFormation::WaitConditionHandle" => Ok(Made::new(crate::signal::handle_url(
            &rc.caller.endpoint,
            &rc.caller.region,
            &rc.stack_id,
            &rc.logical,
        )?)),
        // Made with its creation policy in `engine::launch`; without one, from its properties.
        "AWS::CloudFormation::WaitCondition" => super::wait::create(rc, p, None).await,
        other => Err(format!("{other} is not a type doze-cloud makes")),
    }
}

pub(super) async fn update(rc: &Rc, old: &Res, p: &Value) -> Done {
    if rc.ty == "AWS::CloudFormation::Stack" {
        return crate::nested::update(rc, old, p).await;
    }
    if crate::custom::is_custom(&rc.ty) {
        return crate::custom::update(rc, old, p).await;
    }
    if natively_made(&rc.ty) {
        let mut m = Made::new(old.physical.clone().unwrap_or_default());
        m.attrs = old.attrs_map();
        return Ok(m);
    }
    create(rc, p).await
}

pub(super) async fn delete(rc: &Rc, res: &Res) -> Result<(), String> {
    if rc.ty == "AWS::CloudFormation::Stack" {
        return crate::nested::delete(rc, res).await;
    }
    if crate::custom::is_custom(&rc.ty) {
        return crate::custom::delete(rc, res).await;
    }
    if rc.ty == "AWS::CloudFormation::WaitConditionHandle"
        && let Some(url) = &res.physical
    {
        crate::signal::close_handle(url);
    }
    Ok(())
}
