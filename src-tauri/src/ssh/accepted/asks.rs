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
//! changed, and when its Host is removed or re-addressed. A decline stays with
//! its name all the same: shown again there, the key reads declined.
//!
//! The app's windows answer an ask, never the CLI's control server, which only
//! reads them for `dure client host key --wait`.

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
    /// Whether accepting it is one press ([`accepted_at_once`]). The card
    /// reads the lists above; only a phone needs this.
    #[serde(skip)]
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) at_once: bool,
}

/// Whether accepting `ask` is one press on the card: the server showed no
/// other key under its name, no fingerprint given failed to match it, and it
/// replaces no key trusted there or refused there as changed. The card's
/// `keyAskWarns` is its opposite. Only such an ask is accepted from a phone.
pub(in crate::ssh) fn accepted_at_once(ask: &Ask, before: &super::NameRecord) -> bool {
    ask.earlier.is_empty()
        && !before.full
        && before.trusted.iter().all(|trusted| *trusted == ask.fingerprint)
        && before.changed.is_empty()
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

/// Whether `name` is one Dure could ask under: a name a line can be written
/// for. The CLI's control server asks; the Windows build has none.
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn askable_name(name: &str) -> bool {
    writable_name(name).is_ok()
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
        // Keys the person declined under the name, whichever Host showed
        // them: the card for another key warns all the same.
        for refused in asks.declined.get(name).into_iter().flatten() {
            note(refused, EarlierHow::Shown);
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
    /// With `exact`, only the ask under that name and since that time.
    pub(in crate::ssh) fn decline(
        &self,
        host_id: &str,
        fingerprint: &str,
        exact: Option<(&str, &str)>,
    ) -> Result<bool, String> {
        let mut asks = self.asks()?;
        let Some((name, ask)) = asks.names.iter_mut().find(|(name, ask)| {
            ask.host_id == host_id
                && ask.fingerprint == fingerprint
                && ask.state == AskState::Waiting
                && exact.is_none_or(|(exact_name, since)| *name == exact_name && ask.since == since)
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

    /// Ends the Host `host_id`'s asks, as it is removed or dialled elsewhere:
    /// its row no longer stands for their names. Its declines stay with their
    /// names, so a key declined there reads declined again when shown.
    pub(super) fn forget_asks(&self, host_id: &str) -> Result<(), String> {
        let mut asks = self.asks()?;
        let before = asks.names.len();
        asks.names.retain(|_, ask| ask.host_id != host_id);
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
                let at_once = accepted_at_once(&ask, &before);
                KeyAsk {
                    at_once,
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

    /// The asks that wait on the person, for their own paired phones: none of
    /// a Host removed meanwhile.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn waiting_asks(&self) -> Result<Vec<KeyAsk>, String> {
        Ok(self
            .key_asks()?
            .into_iter()
            .filter(|ask| ask.state == AskState::Waiting && !self.removed(&ask.host_id))
            .collect())
    }

    /// What `dure client host key --wait` reads about the Host `host_id`, for
    /// the CLI's control server, following the card under `name` once the
    /// wait has seen it there: Hosts under one name share one card, which
    /// names the Host that asked last, and one line. A Host removed meanwhile
    /// has nothing to wait for. It takes no lock, so a long wait never holds
    /// up the card, and dials nothing: the files are only ever replaced
    /// whole. The card writes its line before it ends the ask, so an ask read
    /// gone here has its line already. The Windows build has no control
    /// server.
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn key_answer(&self, host_id: &str, name: Option<&str>) -> Result<HostKeyAnswer, String> {
        if self.removed(host_id) {
            return Ok(HostKeyAnswer { ask: None, accepted: Vec::new() });
        }
        let mut asks = read_asks(&self.dir.join("key-asks.json"))?;
        let ask = match name {
            Some(name) => asks.names.remove(name).map(|ask| (name.to_string(), ask)),
            // A Host is asked about under the one name it dials; a waiting
            // ask ranks first all the same.
            None => asks
                .names
                .into_iter()
                .filter(|(_, ask)| ask.host_id == host_id)
                .max_by(|(_, one), (_, other)| {
                    (one.state == AskState::Waiting, &one.since)
                        .cmp(&(other.state == AskState::Waiting, &other.since))
                }),
        }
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
            .filter(|key| key.host_id == host_id || Some(key.name.as_str()) == name)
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
        assert!(locked.decline("host-1", &first.fingerprint, None).unwrap());
        // A second Host under the same name gets the same answer.
        let other_host = locked.ask("[db]:22", "host-2", &first, &ASKED, None).unwrap().unwrap();
        assert_eq!(other_host.state, AskState::Declined);
        // Its removal ends its ask, and leaves the decline with the name.
        locked.forget_asks("host-2").unwrap();
        assert!(locked.key_asks().unwrap().is_empty());
        let back = locked.ask("[db]:22", "host-2", &first, &ASKED, None).unwrap().unwrap();
        assert_eq!(back.state, AskState::Declined);
        // Only the person asks again, about the key the row shows.
        assert!(!locked.ask_again("host-2", "[db]:22", &second.fingerprint).unwrap());
        assert!(!locked.ask_again("host-2", "[other]:22", &first.fingerprint).unwrap());
        assert!(locked.ask_again("host-2", "[db]:22", &first.fingerprint).unwrap());
        assert_eq!(locked.key_asks().unwrap()[0].state, AskState::Waiting);
        locked.decline("host-2", &first.fingerprint, None).unwrap();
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
        locked.forget_asks("host-1").unwrap();
        assert!(locked.key_asks().unwrap().is_empty());
        drop(locked);
        keys.forget_removed_host("host-gone").unwrap();
        let locked = keys.lock().unwrap();
        assert_eq!(locked.ask("[db]:22", "host-gone", &first, &ASKED, None).unwrap(), None);
        assert!(locked.key_asks().unwrap().is_empty());
    }

    #[test]
    fn a_waiting_cli_reads_its_hosts_ask_and_follows_the_card_under_its_name() {
        use super::super::{AcceptedLine, Via};
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let (first, second) = (host_key(b"first"), host_key(b"second"));
        // Nothing asked or accepted yet, without a folder.
        let none = keys.key_answer("host-1", None).unwrap();
        assert_eq!(none, HostKeyAnswer { ask: None, accepted: Vec::new() });
        let locked = keys.lock().unwrap();
        locked.ask("[db]:22", "host-1", &first, &ASKED, None).unwrap();
        locked.ask("[other]:22", "host-2", &second, &ASKED, None).unwrap();
        // Read while the card holds the lock: a wait never waits on it.
        let waiting = keys.key_answer("host-1", None).unwrap().ask.unwrap();
        assert_eq!(
            (waiting.name.as_str(), waiting.fingerprint.as_str(), waiting.state),
            ("[db]:22", first.fingerprint.as_str(), AskState::Waiting)
        );
        // Another Host under the same name takes the card over; a wait that
        // follows the name still reads it.
        locked.ask("[db]:22", "host-3", &first, &ASKED, None).unwrap();
        assert_eq!(keys.key_answer("host-1", None).unwrap().ask, None);
        assert_eq!(keys.key_answer("host-1", Some("[db]:22")).unwrap().ask, Some(waiting.clone()));
        // The card writes its line for the Host that asked last, then ends
        // the ask: the wait that follows the name reads that line.
        let line = AcceptedLine::new("[db]:22", &first.key_type, &first.blob, &first.fingerprint, Via::App, "2026-12-15T03:00:00Z", "host-3");
        locked.add_line(&line.unwrap()).unwrap();
        locked.settle("[db]:22").unwrap();
        let answered = keys.key_answer("host-1", Some("[db]:22")).unwrap();
        let accepted = HostAccepted {
            name: "[db]:22".to_string(),
            key_type: first.key_type.clone(),
            fingerprint: first.fingerprint.clone(),
            via: "app".to_string(),
            at: "2026-12-15T03:00:00Z".to_string(),
        };
        assert_eq!(answered, HostKeyAnswer { ask: None, accepted: vec![accepted.clone()] });
        // Without the name, only the Host's own lines count.
        assert!(keys.key_answer("host-1", None).unwrap().accepted.is_empty());
        assert_eq!(keys.key_answer("host-3", None).unwrap().accepted, vec![accepted]);
        locked.decline("host-2", &second.fingerprint, None).unwrap();
        assert_eq!(keys.key_answer("host-2", None).unwrap().ask.unwrap().state, AskState::Declined);
        drop(locked);
        // A Host removed meanwhile has nothing to wait for, under any name.
        keys.forget_removed_host("host-1").unwrap();
        assert_eq!(
            keys.key_answer("host-1", Some("[db]:22")).unwrap(),
            HostKeyAnswer { ask: None, accepted: Vec::new() }
        );
        // Asks that can't be read are an error, never no ask.
        std::fs::write(dir.path().join("ssh/key-asks.json"), b"{not json").unwrap();
        assert!(keys.key_answer("host-2", None).is_err());
    }

    /// The answers `scripts/dure-cli-client-pane.test.mjs` reads as the CLI's
    /// wait does.
    #[test]
    fn a_waits_answers_are_the_ones_the_cli_reads() {
        use super::super::{AcceptedLine, Via};
        let vector: serde_json::Value =
            serde_json::from_str(include_str!("../../../testdata/ssh-host-key-answer-v1.json")).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let shown = host_key(b"vector");
        let locked = keys.lock().unwrap();
        locked.ask("[db]:22", "host-1", &shown, &ASKED, None).unwrap();
        // The vector's time, in place of now.
        let mut asks = locked.asks().unwrap();
        asks.names.get_mut("[db]:22").unwrap().since = "2026-12-15T03:00:00Z".to_string();
        locked.write_asks(&asks).unwrap();
        let waiting = keys.key_answer("host-1", None).unwrap();
        let line = AcceptedLine::new("[db]:22", &shown.key_type, &shown.blob, &shown.fingerprint, Via::App, "2026-12-15T03:01:00Z", "host-1");
        locked.add_line(&line.unwrap()).unwrap();
        locked.settle("[db]:22").unwrap();
        let accepted = keys.key_answer("host-1", Some("[db]:22")).unwrap();
        assert_eq!(vector["hostId"], "host-1");
        assert_eq!(
            vector["answers"],
            serde_json::json!([waiting, accepted]),
            "testdata/ssh-host-key-answer-v1.json"
        );
    }

    #[test]
    fn a_host_removed_or_moved_leaves_no_ask_on_its_row_and_its_decline_with_the_name() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let first = host_key(b"first");
        let locked = keys.lock().unwrap();
        locked.ask("[old]:22", "host-1", &first, &ASKED, None).unwrap();
        locked.decline("host-1", &first.fingerprint, None).unwrap();
        drop(locked);
        // Moved to another address: the declined ask under the old one goes.
        keys.forget_host("host-1").unwrap();
        assert_eq!(keys.key_answer("host-1", None).unwrap().ask, None);
        let locked = keys.lock().unwrap();
        assert!(locked.key_asks().unwrap().is_empty());
        // Another Host's card for another key there names the declined one.
        locked.ask("[old]:22", "host-2", &host_key(b"second"), &ASKED, None).unwrap();
        assert_eq!(
            locked.key_asks().unwrap()[0].earlier,
            vec![Earlier {
                fingerprint: first.fingerprint.clone(),
                how: EarlierHow::Shown
            }]
        );
        // The declined key shown there again reads declined.
        let back = locked.ask("[old]:22", "host-1", &first, &ASKED, None).unwrap().unwrap();
        assert_eq!(back.state, AskState::Declined);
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
