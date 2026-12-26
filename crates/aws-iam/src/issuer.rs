//! The outbound federation issuer's public addresses (`outbound`): `<endpoint>/_doze/sts/issuer/<id>/.well-known/openid-configuration`
//! and `.../.well-known/jwks.json`, which AWS serves at the account's issuer URL. They are served to anyone, unsigned and without
//! the local guard, as AWS's are: a verifier on the machine (an OIDC library, API Gateway's JWT authorizer, STS itself) fetches them
//! as it would AWS's. They say only what is public: the issuer and its public keys. The cache lifetimes are the user guide's
//! ("the JWKS max-age is one hour", the OpenID configuration's one day).
//!
//! And the SNS messages a call queued (a delegation request's notifications), published once the actor has answered: SNS may ask
//! IAM about the publish, which it could not do while the actor waits.

use aws_wire::service::{BoxFuture, Caller, Web, WebReply, WebRequest};
use serde_json::{Value, json};

use crate::core::{Answer, Ask};
use crate::outbound::{ISSUER_PATH, issuer};
use crate::{Shared, Sts};

fn reply(status: u16, body: &Value, max_age: u32) -> WebReply {
    WebReply {
        status,
        headers: vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            ("cache-control".to_owned(), format!("max-age={max_age}")),
        ],
        body: body.to_string().into(),
    }
}

fn not_found() -> WebReply {
    reply(
        404,
        &json!({"Code": "NotFound", "Message": "There is no such issuer."}),
        0,
    )
}

impl Web for Sts {
    fn owns(&self, _host: &str, path: &str) -> bool {
        path.starts_with(ISSUER_PATH)
    }

    /// Public keys, which a verifier fetches as it would AWS's.
    fn open(&self, _path: &str) -> bool {
        true
    }

    fn serve(&self, request: WebRequest) -> BoxFuture<'_, WebReply> {
        Box::pin(async move {
            if request.method != "GET" && request.method != "HEAD" {
                return reply(
                    405,
                    &json!({"Code": "MethodNotAllowed", "Message": "Only GET is served."}),
                    0,
                );
            }
            let rest = request.path.trim_start_matches(ISSUER_PATH);
            let Some((id, file)) = rest.split_once("/.well-known/") else {
                return not_found();
            };
            let Ok(Answer::Json(Some(keys))) = self
                .0
                .driver
                .ask("", Ask::IssuerKeys(id.to_owned()))
                .await
                .map(|(_, a)| a)
            else {
                return not_found();
            };
            let iss = issuer(&request.endpoint, id);
            match file {
                "jwks.json" => reply(200, &keys, 3600),
                "openid-configuration" => reply(
                    200,
                    &json!({
                        "issuer": iss, "jwks_uri": format!("{iss}/.well-known/jwks.json"),
                        "response_types_supported": ["id_token"], "subject_types_supported": ["public"],
                        "id_token_signing_alg_values_supported": ["ES384", "RS256"],
                    }),
                    86_400,
                ),
                _ => not_found(),
            }
        })
    }
}

impl Shared {
    /// Publishes each queued message to its topic on the local SNS, as IAM. A topic that is missing or refuses is logged: the call
    /// that queued it has already succeeded, as AWS's notification is sent after the fact.
    pub(crate) async fn publish(&self, caller: &Caller, messages: Vec<(String, String)>) {
        let Some(peers) = self.peers.as_ref() else {
            return;
        };
        for (topic, message) in messages {
            let body = json!({"TopicArn": topic, "Message": message});
            if let Err(e) = peers.call("iam", caller, "sns", "Publish", &body).await {
                tracing::warn!(
                    "iam: a delegation request's notification could not be published to {topic}: {}",
                    e.message
                );
            }
        }
    }
}
