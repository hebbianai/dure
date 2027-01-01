//! Work's optional incremental catalog. The computer retains only a Snapshot.
//! Hashes follow the two row arrays in wire order, terminals before chats.
//! A phone keeps those hashes even when it drops fields it doesn't know.

use crate::{HubCatalog, HubCatalogEntry, agent_chat::HubChatSession};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

pub enum Request<'a> {
    Whole,
    Changes(Option<&'a Mark>),
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Mark(pub String);

impl std::fmt::Debug for Mark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
enum Key {
    Terminal(String, String, String),
    Chat(String, String),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Part {
    Same,
    // Hash of the replacement, including the case where the layout is now absent.
    Changed(String),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Changes {
    #[serde(skip_serializing_if = "Option::is_none")]
    base: Option<Mark>,
    mark: Mark,
    row_hashes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removed: Vec<Key>,
    #[serde(skip_serializing_if = "Option::is_none")]
    order: Option<Vec<Key>>,
    layout: Part,
    rest: Part,
    check: String,
}

/// The part as it arrived. A later computer may send one this phone can't read,
/// such as a new kind of row. That is a failed check, never an absent part: the
/// few rows beside it would pass for the whole list.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum Received {
    Known(Changes),
    Unreadable,
}

impl<'de> Deserialize<'de> for Received {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        let part = serde_json::Value::deserialize(input)?;
        Ok(serde_json::from_value(part).map_or(Self::Unreadable, Self::Known))
    }
}

/// The complete list's identities and hashes in display order. Never holds a row.
pub struct Snapshot {
    pub mark: Mark,
    rows: Vec<(Key, String)>,
    layout: String,
    rest: String,
}

impl Snapshot {
    /// Approximate allocated bytes for the hub's shared history budget.
    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            + self.mark.0.capacity()
            + self.layout.capacity()
            + self.rest.capacity()
            + self.rows.capacity() * size_of::<(Key, String)>()
            + self
                .rows
                .iter()
                .map(|(key, hash)| {
                    hash.capacity()
                        + match key {
                            Key::Terminal(b, w, s) => b.capacity() + w.capacity() + s.capacity(),
                            Key::Chat(b, a) => b.capacity() + a.capacity(),
                        }
                })
                .sum::<usize>()
    }

    fn check(&self) -> String {
        hash(&(&self.rows, &self.layout, &self.rest))
    }

    fn keys(&self) -> impl Iterator<Item = &Key> {
        self.rows.iter().map(|(key, _)| key)
    }
}

fn hash(value: &impl Serialize) -> String {
    let mut value = serde_json::to_value(value).expect("catalog fields are JSON");
    // Also canonical when another crate enables serde_json/preserve_order.
    value.sort_all_objects();
    let bytes = serde_json::to_vec(&value).expect("JSON value");
    base64::engine::general_purpose::STANDARD_NO_PAD.encode(Sha256::digest(bytes))
}

#[derive(Serialize)]
#[serde(untagged)]
enum Row<'a> {
    Terminal(&'a HubCatalogEntry),
    Chat(&'a HubChatSession),
}

impl Row<'_> {
    fn append(self, list: &mut HubCatalog) {
        match self {
            Self::Terminal(row) => list.sessions.push(row.clone()),
            Self::Chat(row) => list.chat_sessions.push(row.clone()),
        }
    }
}

fn rows(list: &HubCatalog) -> impl Iterator<Item = (Key, Row<'_>)> {
    let terminals = list.sessions.iter().map(|row| {
        (
            Key::Terminal(
                row.box_id.clone(),
                row.workspace_id.clone(),
                row.session_id.clone(),
            ),
            Row::Terminal(row),
        )
    });
    terminals.chain(list.chat_sessions.iter().map(|row| {
        (
            Key::Chat(row.box_id.clone(), row.agent_id.clone()),
            Row::Chat(row),
        )
    }))
}

// Name every field so adding one requires deciding which hash covers it.
// In particular, avoid cloning hundreds of placements just to discard them.
fn rest(list: &HubCatalog) -> HubCatalog {
    HubCatalog {
        changes: None,
        now_unix_ms: None,
        sessions: Vec::new(),
        chat_sessions: Vec::new(),
        layout: None,
        hub_catalog_version: list.hub_catalog_version,
        agent_spawn: list.agent_spawn.clone(),
        unreachable: list.unreachable.clone(),
        push_registration: list.push_registration,
        ssh_key_asks: list.ssh_key_asks.clone(),
        ssh_key_answer: list.ssh_key_answer,
        folder_questions: list.folder_questions.clone(),
        server_folder_questions: list.server_folder_questions.clone(),
        folder_answer: list.folder_answer,
        boxes: list.boxes.clone(),
        held_hosts: list.held_hosts,
        needs_server_key: list.needs_server_key,
        direct_hosts: list.direct_hosts.clone(),
        personal: list.personal,
    }
}

/// Computer side. A duplicate key makes a list ineligible for marks.
pub fn answer(
    list: &HubCatalog,
    mark: Mark,
    base: Option<&Snapshot>,
) -> Option<(HubCatalog, Snapshot)> {
    let mut reply = rest(list);
    let mut snapshot = Snapshot {
        mark,
        rows: Vec::new(),
        layout: hash(&list.layout),
        rest: hash(&reply),
    };
    let mut changes = Changes {
        base: base.map(|old| old.mark.clone()),
        mark: snapshot.mark.clone(),
        row_hashes: Vec::new(),
        removed: Vec::new(),
        order: None,
        layout: Part::Same,
        rest: Part::Same,
        check: String::new(),
    };
    if base.is_some_and(|old| old.rest == snapshot.rest) {
        reply = HubCatalog {
            hub_catalog_version: list.hub_catalog_version,
            ..HubCatalog::default()
        };
    } else {
        changes.rest = Part::Changed(snapshot.rest.clone());
    }
    if base.is_none_or(|old| old.layout != snapshot.layout) {
        changes.layout = Part::Changed(snapshot.layout.clone());
        reply.layout.clone_from(&list.layout);
    }
    let old: HashMap<_, _> = base
        .into_iter()
        .flat_map(|s| &s.rows)
        .map(|(k, h)| (k, h))
        .collect();
    let mut seen = HashSet::new();
    for (key, row) in rows(list) {
        if !seen.insert(key.clone()) {
            return None;
        }
        let digest = hash(&row);
        if old.get(&key).copied() != Some(&digest) {
            row.append(&mut reply);
            changes.row_hashes.push(digest.clone());
        }
        snapshot.rows.push((key, digest));
    }
    if let Some(base) = base {
        changes.removed = base
            .keys()
            .filter(|k| !seen.contains(*k))
            .cloned()
            .collect();
        if base.keys().ne(snapshot.keys()) {
            changes.order = Some(snapshot.keys().cloned().collect());
        }
    }
    changes.check = snapshot.check();
    reply.now_unix_ms = list.now_unix_ms;
    reply.changes = Some(Received::Known(changes));
    Some((reply, snapshot))
}

/// Phone side. Only the complete document is handed to the screen.
pub struct HeldCatalog {
    pub catalog: HubCatalog,
    pub layout_changed: bool,
    snapshot: Option<Snapshot>,
}

impl HeldCatalog {
    pub fn mark(&self) -> Option<&Mark> {
        self.snapshot.as_ref().map(|s| &s.mark)
    }
}

/// Apply to precisely the list named by the request. None asks for a fresh
/// whole list. An unmarked answer is already whole, even from an older hub.
pub fn assemble(mut reply: HubCatalog, held: Option<&HeldCatalog>) -> Option<HeldCatalog> {
    let changes = match reply.changes.take() {
        Some(Received::Known(changes)) => changes,
        Some(Received::Unreadable) => return None,
        None => {
            return Some(HeldCatalog {
                catalog: reply,
                layout_changed: true,
                snapshot: None,
            });
        }
    };
    if changes.row_hashes.len() != reply.sessions.len() + reply.chat_sessions.len() {
        return None;
    }
    let mut all = HashMap::new();
    let mut order = Vec::new();
    let mut base = None;
    if let Some(mark) = &changes.base {
        let held = held?;
        let previous = held.snapshot.as_ref()?;
        if &previous.mark != mark {
            return None;
        }
        base = Some((previous, &held.catalog));
        for ((key, row), (_, digest)) in rows(&held.catalog).zip(&previous.rows) {
            order.push(key.clone());
            all.insert(key, (row, digest));
        }
        for key in &changes.removed {
            all.remove(key)?;
        }
        if let Some(new_order) = changes.order {
            order = new_order;
        }
    } else if changes.order.is_some() || !changes.removed.is_empty() {
        return None;
    }
    let mut seen = HashSet::new();
    for ((key, row), digest) in rows(&reply).zip(&changes.row_hashes) {
        if !seen.insert(key.clone()) {
            return None;
        }
        if base.is_none() {
            order.push(key.clone());
        }
        all.insert(key, (row, digest));
    }
    let (mut catalog, rest) = match changes.rest {
        Part::Changed(digest) => (rest(&reply), digest),
        Part::Same => (rest(base?.1), base?.0.rest.clone()),
    };
    let layout_changed = changes.layout != Part::Same;
    let (layout, layout_hash) = match changes.layout {
        Part::Changed(digest) => (reply.layout.clone(), digest),
        Part::Same => (base?.1.layout.clone(), base?.0.layout.clone()),
    };
    catalog.layout = layout;
    catalog.now_unix_ms = reply.now_unix_ms;
    let mut snapshot = Snapshot {
        mark: changes.mark,
        rows: Vec::new(),
        layout: layout_hash,
        rest,
    };
    for key in order {
        let (row, digest) = all.remove(&key)?;
        // The checked order must also be the order of the actual two arrays.
        if matches!(row, Row::Terminal(_)) && !catalog.chat_sessions.is_empty() {
            return None;
        }
        row.append(&mut catalog);
        snapshot.rows.push((key, digest.clone()));
    }
    if !all.is_empty() || snapshot.check() != changes.check {
        return None;
    }
    Some(HeldCatalog {
        catalog,
        layout_changed,
        snapshot: Some(snapshot),
    })
}

#[cfg(test)]
mod tests;
