//! Contact lists, their topics and their contacts (v2), and list management on a send: `ListManagementOptions` adds the
//! `List-Unsubscribe` headers (to a message with one recipient, as AWS does) pointing at a doze address that unsubscribes the
//! contact. Whether a contact opted out does not stop a send here (see the compatibility notes).

use aws_wire::ApiError;
use serde_json::{Value, json};

use crate::core::Core;
use crate::ids::key;
use crate::model::{Contact, ContactList};
use crate::req::{Api, Req, exists, invalid, not_found, page, secs};
use crate::send::Outgoing;

/// (doc) An account has one contact list at most.
const MAX_LISTS: usize = 1;

fn no_list(name: &str) -> ApiError {
    not_found(
        Api::V2,
        "",
        format!("List with name {name} does not exist."),
    )
}

fn no_contact(address: &str) -> ApiError {
    not_found(Api::V2, "", format!("Contact {address} does not exist."))
}

/// A contact's key: region, list, address (lower case).
fn contact_key(region: &str, list: &str, address: &str) -> String {
    key(
        region,
        &format!(
            "{list}/{}",
            crate::address::bare(address).to_ascii_lowercase()
        ),
    )
}

/// The topics' default preferences, as a contact shows them.
fn defaults(list: &ContactList) -> Value {
    list.topics
        .iter()
        .map(|t| json!({"TopicName": t.get("TopicName"), "SubscriptionStatus": t.get("DefaultSubscriptionStatus")}))
        .collect()
}

impl Core {
    fn list_or(&self, region: &str, name: &str) -> Result<&ContactList, ApiError> {
        self.lists
            .get(&key(region, name))
            .ok_or_else(|| no_list(name))
    }

    pub(crate) fn v2_create_list(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let name = r.s("ContactListName").to_owned();
        let k = key(r.region(), &name);
        if self.lists.get(&k).is_some() {
            return Err(exists(
                Api::V2,
                "",
                format!("List with name {name} already exists."),
            ));
        }
        if self.lists.with_prefix(&format!("{}/", r.region())).count() >= MAX_LISTS {
            return Err(ApiError::modeled(
                "LimitExceededException",
                "An account can have only one contact list.",
            ));
        }
        let now = self.now_ms();
        let list = ContactList {
            name,
            description: r.opt("Description").map(str::to_owned),
            topics: r
                .get("Topics")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            created_ms: now,
            updated_ms: now,
            tags: r.tags(),
        };
        self.lists.insert(k, list);
        Ok(json!({}))
    }

    pub(crate) fn v2_get_list(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let l = self.list_or(r.region(), r.s("ContactListName"))?;
        Ok(json!({
            "ContactListName": l.name, "Topics": l.topics, "Description": l.description,
            "CreatedTimestamp": secs(l.created_ms), "LastUpdatedTimestamp": secs(l.updated_ms), "Tags": aws_wire::tags::list(&l.tags),
        }))
    }

    pub(crate) fn v2_list_lists(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let all: Vec<Value> = self
            .lists
            .with_prefix(&format!("{}/", r.region()))
            .map(|(_, l)| json!({"ContactListName": l.name, "LastUpdatedTimestamp": secs(l.updated_ms)}))
            .collect();
        let (shown, next) = page(Api::V2, &all, r.opt("NextToken"), r.int("PageSize"))?;
        Ok(json!({"ContactLists": shown, "NextToken": next}))
    }

    pub(crate) fn v2_update_list(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let now = self.now_ms();
        let k = key(r.region(), r.s("ContactListName"));
        let l = self
            .lists
            .get_mut(&k)
            .ok_or_else(|| no_list(r.s("ContactListName")))?;
        if let Some(t) = r.get("Topics").and_then(Value::as_array) {
            l.topics.clone_from(t);
        }
        if let Some(d) = r.opt("Description") {
            l.description = Some(d.to_owned());
        }
        l.updated_ms = now;
        Ok(json!({}))
    }

    pub(crate) fn v2_delete_list(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let name = r.s("ContactListName");
        self.lists
            .remove(&key(r.region(), name))
            .ok_or_else(|| no_list(name))?;
        let prefix = key(r.region(), &format!("{name}/"));
        let gone: Vec<String> = self
            .contacts
            .with_prefix(&prefix)
            .map(|(k, _)| k.to_owned())
            .collect();
        for k in gone {
            self.contacts.remove(&k);
        }
        Ok(json!({}))
    }

    pub(crate) fn v2_put_contact(&mut self, r: &Req<'_>, create: bool) -> Result<Value, ApiError> {
        let list = r.s("ContactListName").to_owned();
        self.list_or(r.region(), &list)?;
        let address = r.s("EmailAddress").to_owned();
        if !crate::address::valid(&address) {
            return Err(invalid(
                Api::V2,
                format!("Invalid email address <{address}>."),
            ));
        }
        let k = contact_key(r.region(), &list, &address);
        let now = self.now_ms();
        let old = self.contacts.get(&k).cloned();
        match (&old, create) {
            (Some(_), true) => {
                return Err(exists(
                    Api::V2,
                    "",
                    format!("Contact {address} already exists."),
                ));
            }
            (None, false) => return Err(no_contact(&address)),
            _ => {}
        }
        let contact = Contact {
            list,
            address: crate::address::bare(&address),
            preferences: r
                .get("TopicPreferences")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            unsubscribe_all: r.flag("UnsubscribeAll").unwrap_or(false),
            attributes: r.opt("AttributesData").map(str::to_owned),
            created_ms: old.as_ref().map_or(now, |c| c.created_ms),
            updated_ms: now,
        };
        self.contacts.insert(k, contact);
        Ok(json!({}))
    }

    pub(crate) fn v2_get_contact(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let list = self.list_or(r.region(), r.s("ContactListName"))?;
        let address = r.s("EmailAddress");
        let k = contact_key(r.region(), &list.name, address);
        let c = self.contacts.get(&k).ok_or_else(|| no_contact(address))?;
        Ok(json!({
            "ContactListName": c.list, "EmailAddress": c.address, "TopicPreferences": c.preferences,
            "TopicDefaultPreferences": defaults(list), "UnsubscribeAll": c.unsubscribe_all, "AttributesData": c.attributes,
            "CreatedTimestamp": secs(c.created_ms), "LastUpdatedTimestamp": secs(c.updated_ms),
        }))
    }

    pub(crate) fn v2_delete_contact(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let address = r.s("EmailAddress");
        let k = contact_key(r.region(), r.s("ContactListName"), address);
        self.contacts
            .remove(&k)
            .ok_or_else(|| no_contact(address))?;
        Ok(json!({}))
    }

    pub(crate) fn v2_list_contacts(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let list = self.list_or(r.region(), r.s("ContactListName"))?;
        let topic =
            r.v.pointer("/Filter/TopicFilter/TopicName")
                .and_then(Value::as_str);
        let status =
            r.v.pointer("/Filter/FilteredStatus")
                .and_then(Value::as_str);
        let prefix = key(r.region(), &format!("{}/", list.name));
        let all: Vec<Value> = self
            .contacts
            .with_prefix(&prefix)
            .map(|(_, c)| c)
            .filter(|c| status.is_none_or(|s| topic.is_none_or(|t| self.topic_status(list, c, t) == s)))
            .map(|c| {
                json!({"EmailAddress": c.address, "TopicPreferences": c.preferences, "TopicDefaultPreferences": defaults(list),
                    "UnsubscribeAll": c.unsubscribe_all, "LastUpdatedTimestamp": secs(c.updated_ms)})
            })
            .collect();
        let (shown, next) = page(Api::V2, &all, r.opt("NextToken"), r.int("PageSize"))?;
        Ok(json!({"Contacts": shown, "NextToken": next}))
    }

    /// `OPT_IN` or `OPT_OUT`: the contact's own preference for the topic, else the topic's default.
    fn topic_status(&self, list: &ContactList, c: &Contact, topic: &str) -> String {
        let named = |v: &&Value| v.get("TopicName").and_then(Value::as_str) == Some(topic);
        let own = c
            .preferences
            .iter()
            .find(named)
            .and_then(|p| p.get("SubscriptionStatus"));
        let default = list
            .topics
            .iter()
            .find(named)
            .and_then(|t| t.get("DefaultSubscriptionStatus"));
        own.or(default)
            .and_then(Value::as_str)
            .unwrap_or("OPT_OUT")
            .to_owned()
    }

    /// The headers list management adds: `List-Unsubscribe` and the one-click `List-Unsubscribe-Post`, for one recipient only.
    pub(crate) fn list_headers(&self, out: &Outgoing) -> Vec<(String, String)> {
        let Some((list, topic)) = &out.list else {
            return Vec::new();
        };
        let all = [out.to.as_slice(), &out.cc, &out.bcc].concat();
        let [one] = all.as_slice() else {
            return Vec::new();
        };
        let url = unsubscribe_url(&out.endpoint, list, topic.as_deref(), one);
        vec![
            ("List-Unsubscribe".to_owned(), format!("<{url}>")),
            (
                "List-Unsubscribe-Post".to_owned(),
                "List-Unsubscribe=One-Click".to_owned(),
            ),
        ]
    }

    /// Unsubscribes a contact (the doze unsubscribe address): from the topic when one is named, else from the whole list.
    pub(crate) fn unsubscribe(
        &mut self,
        region: &str,
        (list, topic): (&str, Option<&str>),
        address: &str,
    ) -> bool {
        let now = self.now_ms();
        let Some(c) = self.contacts.get_mut(&contact_key(region, list, address)) else {
            return false;
        };
        match topic {
            None => c.unsubscribe_all = true,
            Some(t) => {
                c.preferences
                    .retain(|p| p.get("TopicName").and_then(Value::as_str) != Some(t));
                c.preferences
                    .push(json!({"TopicName": t, "SubscriptionStatus": "OPT_OUT"}));
            }
        }
        c.updated_ms = now;
        true
    }
}

/// The doze address at `endpoint` that unsubscribes `address` (`{{amazonSESUnsubscribeUrl}}` in a template).
pub(crate) fn unsubscribe_url(
    endpoint: &str,
    list: &str,
    topic: Option<&str>,
    address: &str,
) -> String {
    let enc = |s: &str| aws_core::uri::encode(s.as_bytes(), false);
    let mut url = format!(
        "{endpoint}/_doze/ses/unsubscribe?list={}&address={}",
        enc(list),
        enc(&crate::address::bare(address))
    );
    if let Some(t) = topic {
        url.push_str("&topic=");
        url.push_str(&enc(t));
    }
    url
}
