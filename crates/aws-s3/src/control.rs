//! The tag operations of S3 Control (`/v20180820/tags/<arn>`): `ListTagsForResource`, `TagResource` and `UntagResource` on a bucket,
//! over the same tags `GetBucketTagging` reads. Terraform's AWS provider reads a bucket's tags this way since 6.30.
//!
//! S3 Control is an API of its own (service id `S3 Control`, signed as `s3`, version 2018-08-20) and nothing else of it is served.
//! The shapes and paths are those of its published service model; which error a bucket that is not there gets is S3's own (memory).
//! A client puts the account before the host (`123456789012.localhost`), so the endpoint must be a name, not an IP address.

use aws_peers::Need;
use aws_wire::rest::xmlin::{self, Elem};
use aws_wire::service::{Caller, WebReply, WebRequest, WebSignature};
use aws_wire::{ApiError, RequestId};
use bytes::Bytes;
use serde_json::{Value, json};

use crate::Inner;
use crate::answer::{Answer, Out};
use crate::ask::Ask;
use crate::core::Core;
use crate::errors::malformed_xml;
use crate::web::{decode, escape, header, with_ids};

/// Where the tags of a resource are; an ARN follows.
const PATH: &str = "/v20180820/tags/";
/// The namespace of the API's documents.
const NAMESPACE: &str = "http://awss3control.amazonaws.com/doc/2018-08-20/";

pub(crate) fn owns(path: &str) -> bool {
    path.strip_prefix(PATH)
        .is_some_and(|rest| rest.starts_with("arn"))
}

/// What is asked about a bucket's tags.
#[derive(Debug)]
pub(crate) enum Tags {
    List,
    Add(Vec<(String, String)>),
    Remove(Vec<String>),
}

/// One request, and who makes it.
#[derive(Debug)]
pub(crate) struct TagsOf {
    pub(crate) bucket: String,
    pub(crate) caller: Caller,
    pub(crate) what: Tags,
}

impl TagsOf {
    pub(crate) fn need(&self) -> Need {
        let action = match self.what {
            Tags::List => "s3:ListTagsForResource",
            Tags::Add(_) => "s3:TagResource",
            Tags::Remove(_) => "s3:UntagResource",
        };
        Need::new(action, format!("arn:aws:s3:::{}", self.bucket))
    }
}

/// The pairs in a `TagResourceRequest` document.
fn pairs(body: &[u8]) -> Option<Vec<(String, String)>> {
    let doc = xmlin::parse(body).ok()?;
    let named = |e: &Elem, name: &str| e.children.iter().find(|c| c.name == name).cloned();
    named(&doc, "Tags")?
        .children
        .iter()
        .map(|t| Some((named(t, "Key")?.text, named(t, "Value")?.text)))
        .collect()
}

/// The keys in the query, one `tagKeys` for each.
fn keys(query: &str) -> Vec<String> {
    query
        .split('&')
        .filter_map(|p| p.split_once('='))
        .filter(|(k, _)| *k == "tagKeys")
        .map(|(_, v)| decode(v))
        .collect()
}

fn who(req: &WebRequest) -> Result<Caller, ApiError> {
    let (access_key_id, session_token, region) = match &req.signature {
        WebSignature::Signed {
            access_key_id,
            session_token,
            region,
            ..
        } => (access_key_id.clone(), session_token.clone(), region.clone()),
        WebSignature::Unsigned => (
            Caller::ANONYMOUS.to_owned(),
            None,
            aws_core::regions::HOME.to_owned(),
        ),
        WebSignature::Refused(why) => {
            return Err(ApiError::new(403, "SignatureDoesNotMatch", why.clone()));
        }
    };
    Ok(Caller {
        access_key_id,
        account_id: header(req, "x-amz-account-id")
            .unwrap_or(aws_core::account::DEFAULT)
            .to_owned(),
        region,
        endpoint: req.endpoint.clone(),
        service: None,
        session_token,
    })
}

impl Inner {
    /// Answers a request [`owns`] said yes to.
    pub(crate) async fn control(&self, req: &WebRequest) -> WebReply {
        match self.tags(req).await {
            Ok(None) => WebReply {
                status: 204,
                headers: with_ids(Vec::new(), &RequestId::new()),
                body: Bytes::new(),
            },
            Ok(Some(tags)) => xml(200, &listed(&tags), &RequestId::new()),
            Err(e) => {
                let id = RequestId::new();
                xml(e.status, &failed(&e, &id), &id)
            }
        }
    }

    async fn tags(&self, req: &WebRequest) -> Result<Option<Value>, ApiError> {
        let arn = decode(req.path.strip_prefix(PATH).unwrap_or_default());
        let bucket = aws_core::arn::Arn::parse(&arn)
            .filter(|a| a.service == "s3" && a.account.is_empty())
            .map(|a| a.resource.to_owned())
            .filter(|b| !b.is_empty() && !b.contains('/'))
            .ok_or_else(|| {
                ApiError::new(
                    400,
                    "InvalidRequest",
                    format!("doze-cloud keeps the tags of buckets here, and {arn} is not one."),
                )
            })?;
        let what = match req.method.as_str() {
            "GET" => Tags::List,
            "POST" => Tags::Add(pairs(&req.body).ok_or_else(malformed_xml)?),
            "DELETE" => Tags::Remove(keys(&req.query)),
            other => {
                return Err(ApiError::new(
                    405,
                    "MethodNotAllowed",
                    "The specified method is not allowed against this resource.",
                )
                .with("Method", other));
            }
        };
        let caller = who(req)?;
        let listing = matches!(what, Tags::List);
        let region = self
            .locate(Some(&caller.region), &bucket)
            .await
            .map(|(region, _)| region)
            .ok_or_else(|| crate::errors::no_such_bucket(&bucket))?;
        let ask = Ask::Tags(Box::new(TagsOf {
            bucket,
            caller,
            what,
        }));
        let out = self.ask(&region, ask).await?;
        Ok(listing.then_some(out.json))
    }
}

impl Core {
    /// Reads or changes a bucket's tags. A change keeps the tags it does not name, unlike `PutBucketTagging`.
    pub(crate) fn tags_of(&mut self, asked: TagsOf) -> Answer {
        let mut tags = self.bucket_tags(&asked.bucket)?;
        match asked.what {
            Tags::List => return Out::json(json!({"TagSet": crate::tagging::tags_json(&tags)})),
            Tags::Add(new) => {
                tags.retain(|(k, _)| !new.iter().any(|(n, _)| n == k));
                tags.extend(new);
            }
            Tags::Remove(gone) => tags.retain(|(k, _)| !gone.contains(k)),
        }
        self.set_bucket_tags(&asked.bucket, &tags)
    }
}

fn listed(tags: &Value) -> String {
    let text = |t: &Value, k: &str| escape(t.get(k).and_then(Value::as_str).unwrap_or_default());
    let items: String = tags
        .get("TagSet")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|t| {
            format!(
                "<Tag><Key>{}</Key><Value>{}</Value></Tag>",
                text(t, "Key"),
                text(t, "Value")
            )
        })
        .collect();
    format!(
        "<ListTagsForResourceResult xmlns=\"{NAMESPACE}\"><Tags>{items}</Tags></ListTagsForResourceResult>"
    )
}

/// S3 Control wraps its errors, which S3 does not.
fn failed(e: &ApiError, id: &RequestId) -> String {
    format!(
        "<ErrorResponse><Error><Code>{}</Code><Message>{}</Message></Error><RequestId>{}</RequestId></ErrorResponse>",
        escape(&e.code),
        escape(&e.message),
        id.as_str()
    )
}

fn xml(status: u16, document: &str, id: &RequestId) -> WebReply {
    WebReply {
        status,
        headers: with_ids(
            vec![("content-type".to_owned(), "application/xml".to_owned())],
            id,
        ),
        body: Bytes::from(format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{document}"
        )),
    }
}
