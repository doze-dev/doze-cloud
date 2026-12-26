//! What a v2 call names that SES does not keep itself, looked up before the call runs: the SNS topic of an event destination
//! (SNS is asked over the bus) and the dedicated IP pool of a configuration set (doze-cloud is asked, `Settings::pools`).

use aws_model_sesv2::Operation;
use aws_wire::ApiError;
use aws_wire::input::In;
use aws_wire::service::Call;
use serde_json::json;

use crate::api::Api;
use crate::core::Core;
use crate::errors::invalid;

impl Core {
    /// The refusal of a call that names a topic or a pool that is not there; `None` when the call may run.
    pub(crate) async fn unknown_reference(&self, call: &Call, api: Api) -> Option<ApiError> {
        if api != Api::V2 {
            return None;
        }
        let r = In::of(&aws_model_sesv2::tables::TABLES, call);
        let set = r.s("ConfigurationSetName");
        let exists = self.set(r.region(), set).is_some();
        match Operation::from_index(call.op)? {
            Operation::CreateConfigurationSet if !exists => {
                self.unknown_pool(&r, "/DeliveryOptions/SendingPoolName")
                    .await
            }
            Operation::PutConfigurationSetDeliveryOptions if exists => {
                self.unknown_pool(&r, "/SendingPoolName").await
            }
            Operation::CreateConfigurationSetEventDestination
            | Operation::UpdateConfigurationSetEventDestination
                if exists =>
            {
                self.unknown_topic(&r).await
            }
            _ => None,
        }
    }

    async fn unknown_pool(&self, r: &In<'_>, at: &str) -> Option<ApiError> {
        let pool = r.pointer(at)?.as_str()?;
        let there = self
            .settings
            .pools
            .as_ref()?
            .has(r.account(), r.region(), pool)
            .await;
        (!there).then(|| invalid(Api::V2, format!("SendingPool <{pool}> doesn't exist")))
    }

    /// Only SNS saying the topic is not there refuses the call: with SNS off, or failing another way, the name is taken.
    async fn unknown_topic(&self, r: &In<'_>) -> Option<ApiError> {
        let arn = r
            .pointer("/EventDestination/SnsDestination/TopicArn")?
            .as_str()?;
        let peers = self.peers.as_ref()?;
        let ask = json!({"TopicArn": arn});
        let answer = peers
            .call("ses", r.caller(), "sns", "GetTopicAttributes", &ask)
            .await;
        (answer.err()?.shape.as_deref() == Some("NotFoundException")).then(|| {
            invalid(
                Api::V2,
                format!("No account can be found for SNS topic <{arn}>."),
            )
        })
    }
}
