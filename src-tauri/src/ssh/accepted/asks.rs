//! Keys waiting for a person: a registered Host's server showed a key that
//! nothing on file says anything about, and the person accepts or declines it
//! on a card in the app.
//!
//! `<Dure home>/ssh/key-asks.json` keeps one ask per known_hosts name, as the
//! record keeps what Dure said, so a second Host under the same name gets the
//! same answer. An ask holds the key exactly as it was shown: accepting writes
//! that key, never whatever the server shows by then.
//!
//! - `waiting`: the card shows it. Another key shown for the name takes its
//!   place, and the card names the earlier one as a warning. So does a
//!   fingerprint given on the command line that the key didn't match.
//! - `declined`: no card for that key again until the person asks again from
//!   the Host's row. Another key shown for the name asks anew; the decline
//!   stays with the name, so the declined key shown again reads declined.
//!
//! An ask goes once its key is accepted, once its name reads trusted or
//! changed, and, while it waits, when its Host is removed or re-addressed. A
//! decline stays with its name.
//!
//! The app's windows answer an ask, never the CLI's control server.

use super::{listing, read_bounded, replace, writable_name, Locked};
use hmux_ssh_transport::HostKey;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const ASKS_VERSION: u32 = 1;
/// Names asked about at once, and names with declines: few enough that the
/// file stays well under what is read back.
const MAX_ASK_NAMES: usize = 512;
/// Earlier keys and fingerprints one ask names. One more takes the oldest's
/// place.
const MAX_EARLIER: usize = 8;
/// Keys declined under one name. One more takes the oldest's place.
const MAX_DECLINED: usize = 16;

/// Whether an ask waits for the person or they declined it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum AskState {
    Waiting,
    Declined,
}

/// How an earlier fingerprint came up for the name while the ask stood.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum EarlierHow {
    /// The server showed that key before this one.
    Shown,
    /// It was given on the command line, and the key shown was not it.
    Given,
}

/// A fingerprint that came up for the name before the key an ask holds.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Earlier {
    pub(crate) fingerprint: String,
    pub(crate) how: EarlierHow,
}

/// A key waiting for the person, or one they declined.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::ssh) struct Ask {
    /// The Host that asked last.
    pub(in crate::ssh) host_id: String,
    pub(in crate::ssh) key_type: String,
    /// The key in base64, as the server showed it.
    pub(in crate::ssh) blob: String,
    pub(in crate::ssh) fingerprint: String,
    /// The host key algorithms the check asked for, in order: what a
    /// connection's reading needs to judge the key again.
    pub(in crate::ssh) asked: Vec<String>,
    pub(in crate::ssh) state: AskState,
    /// When the key was read, declined, or asked again, as
    /// `YYYY-MM-DDTHH:MM:SSZ`.
    pub(in crate::ssh) since: String,
    #[serde(default)]
    pub(in crate::ssh) earlier: Vec<Earlier>,
}

/// Every name's ask.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Asks {
    version: u32,
    #[serde(default)]
    names: BTreeMap<String, Ask>,
    /// The fingerprints the person declined, by name. A decline outlives the
    /// ask that held it: another key taking its place, or the name reading
    /// trusted or changed for a while, doesn't undo it.
    #[serde(default)]
    declined: BTreeMap<String, Vec<String>>,
}

impl Asks {
    fn new() -> Self {
        Self {
            version: ASKS_VERSION,
            names: BTreeMap::new(),
            declined: BTreeMap::new(),
        }
    }
}

/// What a receipt says about the ask for its Host's key.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AskReceipt {
    pub(crate) state: AskState,
    pub(crate) since: String,
}

/// An ask as the app's card and the Host's row show it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KeyAsk {
    /// The known_hosts name the key would be filed under.
    pub(crate) name: String,
    pub(crate) host_id: String,
    pub(crate) key_type: String,
    pub(crate) fingerprint: String,
    pub(crate) state: AskState,
    pub(crate) since: String,
    pub(crate) earlier: Vec<Earlier>,
    /// Other keys trusted for the name before: accepting this one replaces
    /// them.
    pub(crate) replaces: Vec<String>,
    /// Keys Dure refused for the name as changed before, this one included
    /// where it was.
    pub(crate) changed_before: Vec<String>,
}

/// What `dure client host key --wait` reads about a Host: the ask for its key,
/// if one stands, and the keys Dure's known_hosts holds for it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HostKeyAnswer {
    pub(crate) ask: Option<HostAsk>,
    pub(crate) accepted: Vec<HostAccepted>,
}

/// The ask that stands for a Host's key.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HostAsk {
    /// The known_hosts name the key would be filed under.
    pub(crate) name: String,
    pub(crate) key_type: String,
    pub(crate) fingerprint: String,
    pub(crate) state: AskState,
    pub(crate) since: String,
}

/// A key Dure's known_hosts holds for a Host.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HostAccepted {
    pub(crate) name: String,
    pub(crate) key_type: String,
    pub(crate) fingerprint: String,
    /// `app`, on the card, or `fingerprint`, given on the command line.
    pub(crate) via: String,
    pub(crate) at: String,
}

/// Every ask in the file at `path` now. Asks that can't be read are an error:
/// a decline must never read as no answer.
fn read_asks(path: &std::path::Path) -> Result<Asks, String> {
    let Some(bytes) = read_bounded(path)? else {
        return Ok(Asks::new());
    };
    let asks: Asks = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Dure's SSH key asks can't be read: {error}"))?;
    if asks.version != ASKS_VERSION {
        return Err(format!(
            "Dure's SSH key asks are version {}, which this app does not read",
            asks.version
        ));
    }
    Ok(asks)
}

/// Now, as an ask and a line write it.
pub(in crate::ssh) fn now() -> String {
    chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now())
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

impl Locked<'_> {
    fn asks_path(&self) -> std::path::PathBuf {
        self.keys.dir.join("key-asks.json")
    }

    fn asks(&self) -> Result<Asks, String> {
        read_asks(&self.asks_path())
    }

    fn write_asks(&self, asks: &Asks) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(asks)
            .map_err(|error| format!("Dure's SSH key asks can't be written: {error}"))?;
        replace(&self.keys.dir, &self.asks_path(), &json)?;
        listing::changed(&self.keys.dir);
        Ok(())
    }

    /// Asks the person about `key`, which the Host `host_id`'s server showed
    /// for `name` after the check asked for `asked`, and answers what the
    /// receipt says. `given` is a fingerprint given on the command line that
    /// the key didn't match. A decline of this same key stands; another key
    /// takes a waiting or declined ask's place and names the earlier one; a
    /// key declined under the name before reads declined again. A Host
    /// removed meanwhile asks nothing, nor does a name no line could be
    /// written under.
    pub(in crate::ssh) fn ask(
        &self,
        name: &str,
        host_id: &str,
        key: &HostKey,
        asked: &[&str],
        given: Option<&str>,
    ) -> Result<Option<AskReceipt>, String> {
        if self.host_removed(host_id) || writable_name(name).is_err() {
            return Ok(None);
        }
        let mut asks = self.asks()?;
        if !asks.names.contains_key(name) && asks.names.len() >= MAX_ASK_NAMES {
            return Err(format!("Dure has no room to ask about another name than its {MAX_ASK_NAMES}"));
        }
        let declined = asks
            .declined
            .get(name)
            .is_some_and(|keys| keys.contains(&key.fingerprint));
        let before = asks.names.get(name).cloned();
        let mut earlier = before.as_ref().map(|ask| ask.earlier.clone()).unwrap_or_default();
        // The key on the card is never one it warns about.
        earlier.retain(|seen| seen.fingerprint != key.fingerprint);
        let mut note = |fingerprint: &str, how: EarlierHow| {
            if fingerprint == key.fingerprint
                || earlier.iter().any(|seen| seen.fingerprint == fingerprint)
            {
                return;
            }
            if earlier.len() >= MAX_EARLIER {
                earlier.remove(0);
            }
            earlier.push(Earlier {
                fingerprint: fingerprint.to_string(),
                how,
            });
        };
        if let Some(before) = &before {
            note(&before.fingerprint, EarlierHow::Shown);
        }
        if let Some(given) = given {
            note(given, EarlierHow::Given);
        }
        // A decline holds for its key under the name.
        let state = if declined { AskState::Declined } else { AskState::Waiting };
        // The same key in the same state keeps its card, and its hold, as it
        // was.
        let since = before
            .as_ref()
            .filter(|ask| ask.fingerprint == key.fingerprint && ask.state == state)
            .map_or_else(now, |ask| ask.since.clone());
        let ask = Ask {
            host_id: host_id.to_string(),
            key_type: key.key_type.clone(),
            blob: key.blob.clone(),
            fingerprint: key.fingerprint.clone(),
            asked: asked.iter().map(|algorithm| (*algorithm).to_string()).collect(),
            state,
            since,
            earlier,
        };
        let receipt = AskReceipt {
            state: ask.state,
            since: ask.since.clone(),
        };
        if before.as_ref() != Some(&ask) {
            asks.names.insert(name.to_string(), ask);
            self.write_asks(&asks)?;
        }
        Ok(Some(receipt))
    }

    /// Ends the ask for `name`: its key is accepted, or the name reads
    /// trusted or changed now, so there is nothing to answer. Its declines
    /// stay.
    pub(in crate::ssh) fn settle(&self, name: &str) -> Result<(), String> {
        let mut asks = self.asks()?;
        if asks.names.remove(name).is_some() {
            self.write_asks(&asks)?;
        }
        Ok(())
    }

    /// The ask the card answers: the one under `name` for the Host `host_id`
    /// holding `fingerprint` and waiting. An ask for it under another name has
    /// gone stale, as the Host's settings changed, and is ended.
    pub(in crate::ssh) fn waiting(
        &self,
        name: &str,
        host_id: &str,
        fingerprint: &str,
    ) -> Result<Option<Ask>, String> {
        let mut asks = self.asks()?;
        let theirs = |ask: &Ask| {
            ask.host_id == host_id && ask.fingerprint == fingerprint && ask.state == AskState::Waiting
        };
        let stale = asks
            .names
            .iter()
            .filter(|(under, ask)| under.as_str() != name && theirs(ask))
            .map(|(under, _)| under.clone())
            .collect::<Vec<_>>();
        if !stale.is_empty() {
            for under in &stale {
                asks.names.remove(under);
            }
            self.write_asks(&asks)?;
        }
        Ok(asks.names.get(name).filter(|ask| theirs(ask)).cloned())
    }

    /// Declines the waiting ask for the Host `host_id` holding `fingerprint`,
    /// and keeps the decline with its name. Answers whether there was one.
    pub(in crate::ssh) fn decline(&self, host_id: &str, fingerprint: &str) -> Result<bool, String> {
        let mut asks = self.asks()?;
        let Some((name, ask)) = asks.names.iter_mut().find(|(_, ask)| {
            ask.host_id == host_id && ask.fingerprint == fingerprint && ask.state == AskState::Waiting
        }) else {
            return Ok(false);
        };
        ask.state = AskState::Declined;
        ask.since = now();
        let name = name.clone();
        if !asks.declined.contains_key(&name) && asks.declined.len() >= MAX_ASK_NAMES {
            return Err(format!("Dure has no room to keep a decline for another name than its {MAX_ASK_NAMES}"));
        }
        let declined = asks.declined.entry(name).or_default();
        if !declined.iter().any(|kept| kept == fingerprint) {
            if declined.len() >= MAX_DECLINED {
                declined.remove(0);
            }
            declined.push(fingerprint.to_string());
        }
        self.write_asks(&asks)?;
        Ok(true)
    }

    /// Asks again about the key `fingerprint` the person declined under
    /// `name` for the Host `host_id`, the one its row shows. Answers whether
    /// there was one.
    pub(in crate::ssh) fn ask_again(
        &self,
        host_id: &str,
        name: &str,
        fingerprint: &str,
    ) -> Result<bool, String> {
        let mut asks = self.asks()?;
        let Some(ask) = asks.names.get_mut(name).filter(|ask| {
            ask.host_id == host_id && ask.fingerprint == fingerprint && ask.state == AskState::Declined
        }) else {
            return Ok(false);
        };
        ask.state = AskState::Waiting;
        ask.since = now();
        if let Some(declined) = asks.declined.get_mut(name) {
            declined.retain(|kept| kept != fingerprint);
            if declined.is_empty() {
                asks.declined.remove(name);
            }
        }
        self.write_asks(&asks)?;
        Ok(true)
    }

    /// Ends what the Host `host_id` waits for, as it is removed or dialled
    /// elsewhere. Its declines stay with their names.
    pub(super) fn forget_waiting(&self, host_id: &str) -> Result<(), String> {
        let mut asks = self.asks()?;
        let before = asks.names.len();
        asks.names
            .retain(|_, ask| !(ask.host_id == host_id && ask.state == AskState::Waiting));
        if asks.names.len() != before {
            self.write_asks(&asks)?;
        }
        Ok(())
    }

    /// Every ask, as the card and the rows show them. Without the record a
    /// card couldn't say which keys it replaces, so there are none: no key is
    /// accepted without it anyway.
    fn key_asks(&self) -> Result<Vec<KeyAsk>, String> {
        let asks = self.asks()?;
        if asks.names.is_empty() {
            return Ok(Vec::new());
        }
        let record = self.record()?;
        Ok(asks
            .names
            .into_iter()
            .map(|(name, ask)| {
                let before = record.of(&name);
                KeyAsk {
                    replaces: before
                        .trusted
                        .iter()
                        .filter(|fingerprint| **fingerprint != ask.fingerprint)
                        .cloned()
                        .collect(),
                    changed_before: before.changed.into_iter().collect(),
                    name,
                    host_id: ask.host_id,
                    key_type: ask.key_type,
                    fingerprint: ask.fingerprint,
                    state: ask.state,
                    since: ask.since,
                    earlier: ask.earlier,
                }
            })
            .collect())
    }
}

impl super::DureKeys {
    /// Every ask, for the app's card and the SSH hosts list. Where the lock
    /// can't be taken and no asks were ever kept, there are none.
    pub(crate) fn key_asks(&self) -> Result<Vec<KeyAsk>, String> {
        match self.lock() {
            Ok(locked) => locked.key_asks(),
            Err(_) if !self.dir.join("key-asks.json").exists() => Ok(Vec::new()),
            Err(failure) => Err(failure),
        }
    }

    /// What `dure client host key --wait` reads about the Host `host_id`, for
    /// the CLI's control server. It takes no lock, so a long wait never holds
    /// up the card, and dials nothing: both files are only ever replaced
    /// whole. The card writes its line before it ends the ask, so an ask read
    /// gone here has its line already.
    pub(crate) fn key_answer(&self, host_id: &str) -> Result<HostKeyAnswer, String> {
        let asks = read_asks(&self.dir.join("key-asks.json"))?;
        // One Host's key is asked about under one name; one left under a
        // name the Host no longer dials ranks behind a waiting one.
        let ask = asks
            .names
            .into_iter()
            .filter(|(_, ask)| ask.host_id == host_id)
            .max_by(|(_, one), (_, other)| {
                (one.state == AskState::Waiting, &one.since)
                    .cmp(&(other.state == AskState::Waiting, &other.since))
            })
            .map(|(name, ask)| HostAsk {
                name,
                key_type: ask.key_type,
                fingerprint: ask.fingerprint,
                state: ask.state,
                since: ask.since,
            });
        let accepted = self
            .accepted_lines()?
            .into_iter()
            .filter(|key| key.host_id == host_id)
            .map(|key| HostAccepted {
                name: key.name,
                key_type: key.key_type,
                fingerprint: key.fingerprint,
                via: key.via,
                at: key.at,
            })
            .collect();
        Ok(HostKeyAnswer { ask, accepted })
    }
}

/// Every key waiting for the person or declined, for the app's card and the
/// SSH hosts list.
#[tauri::command]
pub(crate) async fn ssh_host_key_asks() -> Result<Vec<KeyAsk>, String> {
    tauri::async_runtime::spawn_blocking(|| match super::DureKeys::of_user() {
        Some(keys) => keys.key_asks(),
        None => Ok(Vec::new()),
    })
    .await
    .map_err(|error| format!("ssh_host_key_asks_task_failed: {error}"))?
}

/// Asks again, from the Host's row, about the key `fingerprint` the person
/// declined under `name` for the Host `host_id`. Answers whether there was
/// one. It trusts nothing: the card that comes back stands in the main
/// window.
#[tauri::command]
pub(crate) async fn ssh_host_key_ask_again(
    host_id: String,
    name: String,
    fingerprint: String,
) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let keys = super::DureKeys::of_user().ok_or("Dure's home can't be found")?;
        keys.lock()?.ask_again(&host_id, &name, &fingerprint)
    })
    .await
    .map_err(|error| format!("ssh_host_key_ask_again_task_failed: {error}"))?
}

#[cfg(test)]
mod tests {
    use super::super::tests::key;
    use super::super::DureKeys;
    use super::*;

    fn host_key(body: &[u8]) -> HostKey {
        let (blob, fingerprint) = key(body);
        HostKey {
            key_type: "ssh-ed25519".to_string(),
            blob,
            fingerprint,
        }
    }

    const ASKED: [&str; 2] = ["ssh-ed25519", "rsa-sha2-512"];

    #[test]
    fn a_key_shown_again_keeps_its_ask_and_another_takes_its_place_naming_the_first() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let (first, second) = (host_key(b"first"), host_key(b"second"));
        let locked = keys.lock().unwrap();
        let asked = locked.ask("[db]:22", "host-1", &first, &ASKED, None).unwrap().unwrap();
        assert_eq!(asked.state, AskState::Waiting);
        // The same key again: the card and its hold stay as they were.
        let again = locked.ask("[db]:22", "host-1", &first, &ASKED, None).unwrap().unwrap();
        assert_eq!(again, asked);
        let other = locked
            .ask("[db]:22", "host-1", &second, &ASKED, Some("SHA256:given"))
            .unwrap()
            .unwrap();
        assert_eq!(other.state, AskState::Waiting);
        let listed = locked.key_asks().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].fingerprint, second.fingerprint);
        assert_eq!(
            listed[0].earlier,
            vec![
                Earlier {
                    fingerprint: first.fingerprint.clone(),
                    how: EarlierHow::Shown
                },
                Earlier {
                    fingerprint: "SHA256:given".to_string(),
                    how: EarlierHow::Given
                },
            ]
        );
    }

    #[test]
    fn a_decline_holds_for_its_key_under_its_name_whichever_host_asks() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let (first, second) = (host_key(b"first"), host_key(b"second"));
        let locked = keys.lock().unwrap();
        locked.ask("[db]:22", "host-1", &first, &ASKED, None).unwrap();
        assert!(locked.decline("host-1", &first.fingerprint).unwrap());
        // A second Host under the same name gets the same answer.
        let other_host = locked.ask("[db]:22", "host-2", &first, &ASKED, None).unwrap().unwrap();
        assert_eq!(other_host.state, AskState::Declined);
        // Its removal leaves the decline with the name.
        locked.forget_waiting("host-2").unwrap();
        assert_eq!(locked.key_asks().unwrap()[0].state, AskState::Declined);
        // Only the person asks again, about the key the row shows.
        assert!(!locked.ask_again("host-2", "[db]:22", &second.fingerprint).unwrap());
        assert!(!locked.ask_again("host-2", "[other]:22", &first.fingerprint).unwrap());
        assert!(locked.ask_again("host-2", "[db]:22", &first.fingerprint).unwrap());
        assert_eq!(locked.key_asks().unwrap()[0].state, AskState::Waiting);
        locked.decline("host-2", &first.fingerprint).unwrap();
        // Another key asks anew; the declined one shown again reads declined,
        // and the card never warns about its own key.
        let new_key = locked.ask("[db]:22", "host-2", &second, &ASKED, None).unwrap().unwrap();
        assert_eq!(new_key.state, AskState::Waiting);
        locked.settle("[db]:22").unwrap();
        let back = locked.ask("[db]:22", "host-2", &first, &ASKED, None).unwrap().unwrap();
        assert_eq!(back.state, AskState::Declined);
        locked.ask("[db]:22", "host-2", &second, &ASKED, None).unwrap();
        locked.ask("[db]:22", "host-2", &first, &ASKED, None).unwrap();
        let listed = locked.key_asks().unwrap();
        assert_eq!(listed[0].state, AskState::Declined);
        assert_eq!(
            listed[0].earlier,
            vec![Earlier {
                fingerprint: second.fingerprint.clone(),
                how: EarlierHow::Shown
            }]
        );
    }

    #[test]
    fn a_name_no_line_could_be_written_under_gets_no_card() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let locked = keys.lock().unwrap();
        for name in ["db@example", "db,other", "*.example"] {
            assert_eq!(locked.ask(name, "host-1", &host_key(b"k"), &ASKED, None).unwrap(), None, "{name}");
        }
        assert!(locked.key_asks().unwrap().is_empty());
    }

    #[test]
    fn an_ask_for_a_host_that_moved_is_stale_and_one_for_a_removed_host_is_never_made() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let first = host_key(b"first");
        let locked = keys.lock().unwrap();
        locked.ask("[old]:22", "host-1", &first, &ASKED, None).unwrap();
        // Its Host is now looked up under another name.
        assert_eq!(locked.waiting("[new]:22", "host-1", &first.fingerprint).unwrap(), None);
        assert!(locked.key_asks().unwrap().is_empty());
        locked.ask("[db]:22", "host-1", &first, &ASKED, None).unwrap();
        // Only the waiting ask with that key answers.
        assert_eq!(locked.waiting("[db]:22", "host-1", "SHA256:other").unwrap(), None);
        assert!(locked.waiting("[db]:22", "host-1", &first.fingerprint).unwrap().is_some());
        locked.forget_waiting("host-1").unwrap();
        assert!(locked.key_asks().unwrap().is_empty());
        drop(locked);
        keys.forget_removed_host("host-gone").unwrap();
        let locked = keys.lock().unwrap();
        assert_eq!(locked.ask("[db]:22", "host-gone", &first, &ASKED, None).unwrap(), None);
        assert!(locked.key_asks().unwrap().is_empty());
    }

    #[test]
    fn a_waiting_cli_reads_its_hosts_ask_and_the_line_the_card_wrote_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let (first, second) = (host_key(b"first"), host_key(b"second"));
        // Nothing asked or accepted yet, without a folder.
        let none = keys.key_answer("host-1").unwrap();
        assert_eq!(none, HostKeyAnswer { ask: None, accepted: Vec::new() });
        let locked = keys.lock().unwrap();
        locked.ask("[db]:22", "host-1", &first, &ASKED, None).unwrap();
        locked.ask("[other]:22", "host-2", &second, &ASKED, None).unwrap();
        // Read while the card holds the lock: a wait never waits on it.
        let waiting = keys.key_answer("host-1").unwrap().ask.unwrap();
        assert_eq!(
            (waiting.name.as_str(), waiting.fingerprint.as_str(), waiting.state),
            ("[db]:22", first.fingerprint.as_str(), AskState::Waiting)
        );
        locked.decline("host-1", &first.fingerprint).unwrap();
        assert_eq!(keys.key_answer("host-1").unwrap().ask.unwrap().state, AskState::Declined);
        // A waiting ask left under a name the Host dials now ranks first.
        locked.ask("[db.new]:22", "host-1", &second, &ASKED, None).unwrap();
        let ranked = keys.key_answer("host-1").unwrap().ask.unwrap();
        assert_eq!((ranked.name.as_str(), ranked.state), ("[db.new]:22", AskState::Waiting));
        // The card writes its line, then ends the ask: only this Host's line.
        use super::super::{AcceptedLine, Via};
        for (name, key, host) in [("[db.new]:22", &second, "host-1"), ("[other]:22", &second, "host-2")] {
            let line = AcceptedLine::new(name, &key.key_type, &key.blob, &key.fingerprint, Via::App, "2026-12-15T03:00:00Z", host);
            locked.add_line(&line.unwrap()).unwrap();
        }
        locked.settle("[db.new]:22").unwrap();
        let answer = keys.key_answer("host-1").unwrap();
        assert_eq!(answer.ask.unwrap().state, AskState::Declined);
        assert_eq!(
            answer.accepted,
            vec![HostAccepted {
                name: "[db.new]:22".to_string(),
                key_type: second.key_type.clone(),
                fingerprint: second.fingerprint.clone(),
                via: "app".to_string(),
                at: "2026-12-15T03:00:00Z".to_string(),
            }]
        );
        // Asks that can't be read are an error, never no ask.
        std::fs::write(dir.path().join("ssh/key-asks.json"), b"{not json").unwrap();
        assert!(keys.key_answer("host-1").is_err());
    }

    #[test]
    fn asks_that_cant_be_read_are_never_taken_for_none() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let locked = keys.lock().unwrap();
        std::fs::write(dir.path().join("ssh/key-asks.json"), b"{not json").unwrap();
        assert!(locked.ask("[db]:22", "host-1", &host_key(b"k"), &ASKED, None).is_err());
        assert!(locked.key_asks().is_err());
    }

    #[test]
    fn an_ask_names_the_keys_it_would_replace_and_the_ones_refused_as_changed() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let (trusted, refused, new) = (host_key(b"trusted"), host_key(b"refused"), host_key(b"new"));
        use super::super::Said;
        keys.remember("[db]:22", Said::Trusted(&[trusted.fingerprint.clone(), new.fingerprint.clone()])).unwrap();
        keys.remember("[db]:22", Said::Changed(&refused.fingerprint)).unwrap();
        keys.remember("[db]:22", Said::Changed(&new.fingerprint)).unwrap();
        let locked = keys.lock().unwrap();
        locked.ask("[db]:22", "host-1", &new, &ASKED, None).unwrap();
        let listed = &locked.key_asks().unwrap()[0];
        // The card's own key trusted before is no replacement; refused as
        // changed before, it is named.
        assert_eq!(listed.replaces, vec![trusted.fingerprint.clone()]);
        let mut changed = vec![refused.fingerprint.clone(), new.fingerprint.clone()];
        changed.sort();
        assert_eq!(listed.changed_before, changed);
        // Without the record, no card stands.
        std::fs::write(dir.path().join("ssh/key-record.json"), b"{not json").unwrap();
        assert!(locked.key_asks().is_err());
    }
}
