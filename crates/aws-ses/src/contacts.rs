//! Contact lists, their topics and their contacts (v2), and list management on a send: `ListManagementOptions` adds the
//! `List-Unsubscribe` headers (to a message with one recipient, as AWS does) pointing at a doze address that unsubscribes the
//! contact. Whether a contact opted out does not stop a send here (see the compatibility notes).

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::answer::secs;
use crate::api::Api;
use crate::core::Core;
use crate::errors::{exists, invalid, not_found};
use crate::ids::key;
use crate::model::{Contact, ContactList};
use crate::page::page;
use crate::send::Outgoing;

/// (doc) An account has one contact list at most.
const MAX_LISTS: usize = 1;

fn no_list(name: &str) -> ApiError {
    not_found(
        Api::V2,
        "",
        format!("List with name: {name} doesn't exist."),
    )
}

fn no_contact(address: &str) -> ApiError {
    not_found(Api::V2, "", format!("{address} doesn't exist in List."))
}

/// Refuses a name that is not a contact list's: letters, digits, `_` and `-`, 64 at most.
fn check_name(name: &str) -> Result<(), ApiError> {
    let letters = name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if letters && (1..=64).contains(&name.len()) {
        return Ok(());
    }
    Err(invalid(
        Api::V2,
        "ContactListName can contain up to 64 characters. Only alphanumeric characters, underscores(_) and hyphens(-) are allowed.",
    ))
}

/// Refuses topics of which two have one name.
fn check_topics(topics: &[Value]) -> Result<(), ApiError> {
    let mut seen = std::collections::BTreeSet::new();
    if topics
        .iter()
        .all(|t| seen.insert(t.get("TopicName").and_then(Value::as_str)))
    {
        return Ok(());
    }
    Err(invalid(
        Api::V2,
        "Duplicate topic names are not allowed within a List.",
    ))
}

/// Refuses a contact's preferences and attributes as `list` cannot take them.
fn check_contact(
    list: &ContactList,
    preferences: &[Value],
    attributes: Option<&str>,
) -> Result<(), ApiError> {
    let has = |name: Option<&Value>| list.topics.iter().any(|t| t.get("TopicName") == name);
    if let Some(p) = preferences.iter().find(|p| !has(p.get("TopicName"))) {
        let topic = p
            .get("TopicName")
            .and_then(Value::as_str)
            .unwrap_or_default();
        return Err(invalid(
            Api::V2,
            format!("List: {} doesn't contain Topic: {topic}", list.name),
        ));
    }
    let fits = |a: &str| a.chars().count() <= 1000 && serde_json::from_str::<Value>(a).is_ok();
    if attributes.is_some_and(|a| !a.is_empty() && !fits(a)) {
        return Err(invalid(
            Api::V2,
            "Attributes must be valid JSON and it can contain up to 1000 characters.",
        ));
    }
    Ok(())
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

/// Adds what `contact` says about topics to an answer: its own preferences, and the default of each topic of `list` it
/// says nothing about. Either is left out when there is none.
fn put_preferences(out: &mut Value, list: &ContactList, contact: &Contact) {
    let own = &contact.preferences;
    if !own.is_empty() {
        crate::answer::put(out, "TopicPreferences", json!(own));
    }
    let defaults: Vec<Value> = list
        .topics
        .iter()
        .filter(|t| !own.iter().any(|p| p.get("TopicName") == t.get("TopicName")))
        .map(|t| json!({"TopicName": t.get("TopicName"), "SubscriptionStatus": t.get("DefaultSubscriptionStatus")}))
        .collect();
    if !defaults.is_empty() {
        crate::answer::put(out, "TopicDefaultPreferences", json!(defaults));
    }
}

impl Core {
    fn list_or(&self, region: &str, name: &str) -> Result<&ContactList, ApiError> {
        self.lists
            .get(&key(region, name))
            .ok_or_else(|| no_list(name))
    }

    pub(crate) fn v2_create_list(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.s("ContactListName").to_owned();
        check_name(&name)?;
        // The limit is asked first: with the one list there, making it again is told about the limit too.
        if self.lists.with_prefix(&format!("{}/", r.region())).count() >= MAX_LISTS {
            return Err(invalid(
                Api::V2,
                format!("A maximum of {MAX_LISTS} Lists allowed per account."),
            ));
        }
        let k = key(r.region(), &name);
        let topics: Vec<Value> = r.list("Topics").iter().map(In::to_json).collect();
        check_topics(&topics)?;
        let now = self.now_ms();
        let list = ContactList {
            name,
            description: r.opt("Description").map(str::to_owned),
            topics,
            created_ms: now,
            updated_ms: now,
            tags: r.key_values("Tags", "Key", "Value").into_iter().collect(),
        };
        self.lists.insert(k, list);
        Ok(json!({}))
    }

    pub(crate) fn v2_get_list(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let l = self.list_or(r.region(), r.s("ContactListName"))?;
        Ok(json!({
            "ContactListName": l.name, "Topics": l.topics, "Description": l.description,
            "CreatedTimestamp": secs(l.created_ms), "LastUpdatedTimestamp": secs(l.updated_ms), "Tags": aws_wire::tags::list(&l.tags),
        }))
    }

    pub(crate) fn v2_list_lists(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let all: Vec<Value> = self
            .lists
            .with_prefix(&format!("{}/", r.region()))
            .map(|(_, l)| json!({"ContactListName": l.name, "LastUpdatedTimestamp": secs(l.updated_ms)}))
            .collect();
        let (shown, next) = page(Api::V2, &all, r.opt("NextToken"), r.int("PageSize"))?;
        Ok(json!({"ContactLists": shown, "NextToken": next}))
    }

    pub(crate) fn v2_update_list(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let now = self.now_ms();
        let k = key(r.region(), r.s("ContactListName"));
        let l = self
            .lists
            .get_mut(&k)
            .ok_or_else(|| no_list(r.s("ContactListName")))?;
        if let Some(Value::Array(t)) = r.json("Topics") {
            check_topics(&t)?;
            l.topics = t;
        }
        if let Some(d) = r.opt("Description") {
            l.description = Some(d.to_owned());
        }
        l.updated_ms = now;
        Ok(json!({}))
    }

    pub(crate) fn v2_delete_list(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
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

    pub(crate) fn v2_put_contact(&mut self, r: &In<'_>, create: bool) -> Result<Value, ApiError> {
        let list = r.s("ContactListName").to_owned();
        let found = self.list_or(r.region(), &list)?;
        let address = r.s("EmailAddress").to_owned();
        if !crate::address::valid(&address) {
            return Err(invalid(
                Api::V2,
                format!("EmailAddress <{address}> is invalid"),
            ));
        }
        let given = r.json("TopicPreferences").and_then(|p| match p {
            Value::Array(p) => Some(p),
            _ => None,
        });
        check_contact(
            found,
            given.as_deref().unwrap_or_default(),
            r.opt("AttributesData"),
        )?;
        let k = contact_key(r.region(), &list, &address);
        let now = self.now_ms();
        let old = self.contacts.get(&k).cloned();
        match (&old, create) {
            (Some(_), true) => {
                return Err(exists(
                    Api::V2,
                    "",
                    format!("{address} already exists in List."),
                ));
            }
            (None, false) => return Err(no_contact(&address)),
            _ => {}
        }
        let contact = Contact {
            list,
            address: crate::address::bare(&address),
            // An update that names no preferences keeps them; the attributes are replaced, by none when none are given.
            preferences: given
                .or_else(|| old.as_ref().map(|c| c.preferences.clone()))
                .unwrap_or_default(),
            unsubscribe_all: r.flag("UnsubscribeAll").unwrap_or(false),
            attributes: r.opt("AttributesData").map(str::to_owned),
            created_ms: old.as_ref().map_or(now, |c| c.created_ms),
            updated_ms: now,
        };
        self.contacts.insert(k, contact);
        Ok(json!({}))
    }

    pub(crate) fn v2_get_contact(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let list = self.list_or(r.region(), r.s("ContactListName"))?;
        let address = r.s("EmailAddress");
        let k = contact_key(r.region(), &list.name, address);
        let c = self.contacts.get(&k).ok_or_else(|| no_contact(address))?;
        let mut out = json!({
            "ContactListName": c.list, "EmailAddress": c.address,
            "UnsubscribeAll": c.unsubscribe_all, "AttributesData": c.attributes,
            "CreatedTimestamp": secs(c.created_ms), "LastUpdatedTimestamp": secs(c.updated_ms),
        });
        put_preferences(&mut out, list, c);
        Ok(out)
    }

    pub(crate) fn v2_delete_contact(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let address = r.s("EmailAddress");
        let k = contact_key(r.region(), r.s("ContactListName"), address);
        self.contacts
            .remove(&k)
            .ok_or_else(|| no_contact(address))?;
        Ok(json!({}))
    }

    pub(crate) fn v2_list_contacts(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let list = self.list_or(r.region(), r.s("ContactListName"))?;
        let topic = r
            .pointer("/Filter/TopicFilter/TopicName")
            .and_then(|v| v.as_str());
        let status = r.pointer("/Filter/FilteredStatus").and_then(|v| v.as_str());
        let prefix = key(r.region(), &format!("{}/", list.name));
        let all: Vec<Value> = self
            .contacts
            .with_prefix(&prefix)
            .map(|(_, c)| c)
            .filter(|c| {
                status.is_none_or(|s| topic.is_none_or(|t| self.topic_status(list, c, t) == s))
            })
            .map(|c| {
                let mut out = json!({"EmailAddress": c.address, "UnsubscribeAll": c.unsubscribe_all,
                    "LastUpdatedTimestamp": secs(c.updated_ms)});
                put_preferences(&mut out, list, c);
                out
            })
            .collect();
        // SES gives a list's contacts whole, whatever `PageSize` says.
        let (shown, next) = page(Api::V2, &all, r.opt("NextToken"), Some(1000))?;
        Ok(json!({"Contacts": shown, "NextToken": next}))
    }

    /// `OPT_IN` or `OPT_OUT`: out of every topic for a contact that unsubscribed from all, else the contact's own preference
    /// for the topic, else the topic's default.
    fn topic_status(&self, list: &ContactList, c: &Contact, topic: &str) -> String {
        if c.unsubscribe_all {
            return "OPT_OUT".to_owned();
        }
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
