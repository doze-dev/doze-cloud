//! What a held operation does, read from its name: its verb says the kind (store, read, list, merge, remove, or acknowledge), and
//! the rest of the name, made singular, is the resource family its records are kept under (`CreateMaintenanceWindow`,
//! `GetMaintenanceWindow` and `DescribeMaintenanceWindows` share `MaintenanceWindow`).

use aws_schema::tables::{K_LIST, K_STRUCT, Tables};

/// What a held operation does with what it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Keeps the input as a resource (Create, Put, Register, Associate, Enable, Import).
    Store,
    /// Answers one resource (Get, Describe).
    Read,
    /// Answers every resource of the family (List, and a Describe or Get of a plural with a list in its answer).
    List,
    /// Changes a resource (Update, Modify).
    Merge,
    /// Removes a resource (Delete, Deregister, Disassociate, Disable).
    Remove,
    /// Anything else (Start, Stop, Send, Test...): answered with what the output requires.
    Ack,
}

impl Kind {
    fn named(word: &str) -> Option<Self> {
        Some(match word {
            "store" => Self::Store,
            "read" => Self::Read,
            "list" => Self::List,
            "merge" => Self::Merge,
            "remove" => Self::Remove,
            "ack" => Self::Ack,
            _ => return None,
        })
    }

    /// Whether the kind changes what is kept.
    #[must_use]
    pub fn writes(self) -> bool {
        matches!(self, Self::Store | Self::Merge | Self::Remove)
    }
}

/// The operation's verb (`Create`) and the rest of its name (`MaintenanceWindow`).
pub(super) fn split(name: &str) -> (&str, &str) {
    let at = name
        .char_indices()
        .skip(1)
        .find(|(_, c)| c.is_ascii_uppercase())
        .map_or(name.len(), |(i, _)| i);
    name.split_at(at)
}

/// The singular of a resource name: `Deliveries` is `Delivery`, `Windows` is `Window`; `Status` and `Alias` stay as they are.
#[must_use]
pub(super) fn singular(noun: &str) -> &str {
    if noun.ends_with("ies") {
        return noun; // made singular by `family`, which can own a new string
    }
    for plural_es in ["sses", "uses", "xes", "ches", "shes", "ases"] {
        if noun.ends_with(plural_es) {
            return noun.get(..noun.len() - 2).unwrap_or(noun);
        }
    }
    let keeps = ["ss", "us", "is"].iter().any(|s| noun.ends_with(s));
    match noun.strip_suffix('s') {
        Some(stem) if !keeps && !stem.is_empty() => stem,
        _ => noun,
    }
}

/// The family an operation's records are kept under.
#[must_use]
pub fn family(name: &str) -> String {
    let (_, rest) = split(name);
    match rest.strip_suffix("ies") {
        Some(stem) => format!("{stem}y"),
        None => singular(rest).to_owned(),
    }
}

/// The kind of operation `op` (named `name`) of the API `api`: the notes' override, else its verb.
#[must_use]
pub fn kind(api: &str, tables: &Tables, op: u32, name: &str) -> Kind {
    if let Some(k) = super::notes::kind_of(api, name).and_then(Kind::named) {
        return k;
    }
    let (verb, rest) = split(name);
    match verb {
        "Create" | "Put" | "Register" | "Associate" | "Enable" | "Import" => Kind::Store,
        "List" => Kind::List,
        "Get" | "Describe" if plural(rest) && lists(tables, op) => Kind::List,
        "Get" | "Describe" => Kind::Read,
        "Update" | "Modify" => Kind::Merge,
        "Delete" | "Deregister" | "Disassociate" | "Disable" => Kind::Remove,
        _ => Kind::Ack,
    }
}

fn plural(noun: &str) -> bool {
    noun.ends_with("ies") || singular(noun).len() < noun.len()
}

/// Whether the operation's answer has a list at its top.
fn lists(tables: &Tables, op: u32) -> bool {
    list_member(tables, op).is_some()
}

/// The top-level list of the operation's answer that holds the resources: the first list of structures, else the first list.
pub(super) fn list_member(tables: &Tables, op: u32) -> Option<u32> {
    let shape = tables.op(op)?.output.and_then(|s| tables.shape(s))?;
    let lists: Vec<u32> = (shape.first..shape.first + shape.count)
        .filter(|&i| tables.member(i).is_some_and(|m| m.kind == K_LIST))
        .collect();
    lists
        .iter()
        .copied()
        .find(|&i| {
            tables
                .member(i)
                .and_then(|m| tables.member(m.target))
                .is_some_and(|e| e.kind == K_STRUCT)
        })
        .or_else(|| lists.first().copied())
}

/// Whether an input member names a resource: a label in the path, or a name ending in `Name`, `Id`, `Arn` or `Identifier`, or
/// `Bucket`.
pub(super) fn names_resource(name: &str, bind: u8) -> bool {
    bind == 1
        || bind == 8
        || name == "Bucket"
        || [
            "Name",
            "name",
            "Id",
            "ID",
            "id",
            "Arn",
            "ARN",
            "arn",
            "Identifier",
            "identifier",
        ]
        .iter()
        .any(|s| name.ends_with(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_say_the_family() {
        assert_eq!(family("CreateMaintenanceWindow"), "MaintenanceWindow");
        assert_eq!(family("DescribeMaintenanceWindows"), "MaintenanceWindow");
        assert_eq!(family("DescribeDeliveries"), "Delivery");
        assert_eq!(
            family("GetDomainNameAccessAssociations"),
            "DomainNameAccessAssociation"
        );
        assert_eq!(family("GetStatus"), "Status");
        assert_eq!(family("ListAliases"), "Alias");
        assert_eq!(family("Get"), "");
    }
}
