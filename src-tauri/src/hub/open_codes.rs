//! The one-time codes this app has not settled (#1407).
//!
//! A code's QR may hold an SSH invite, which works without the code. Whoever
//! uses only the invite has keys on the person's servers and is on no device
//! list. So a code is written down here before its invite starts, and stays
//! until a phone has redeemed it or its keys are gone from every server. What
//! is left when the app quits, the next start takes back.
//!
//! An id only names a device. Nothing here opens anything.

use super::kept::Kept;
use dure_phone_hub::pairing_codes::CODE_LIFETIME;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FILE: &str = "hub-open-codes.json";

pub(super) struct OpenCodes(Kept<Listed>);

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    device_ids: Vec<String>,
    // A bad time must never discard the list of devices.
    #[serde(
        default,
        deserialize_with = "times",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    drawn_at_ms: BTreeMap<String, u64>,
    #[serde(
        default,
        deserialize_with = "times",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    invite_ready_at_ms: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hub_only: Vec<String>,
    /// Only IDs this app passed to record. A lost reply can leave an empty
    /// pairing after the removal's last look, even without an invitation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recording: Vec<String>,
}

fn times<'de, D: serde::Deserializer<'de>>(input: D) -> Result<BTreeMap<String, u64>, D::Error> {
    let Value::Object(values) = Value::deserialize(input)? else {
        return Ok(BTreeMap::new());
    };
    Ok(values
        .into_iter()
        .filter_map(|(id, value)| Some((id, value.as_u64()?)))
        .collect())
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
        .unwrap_or_default()
}

/// How long a phone that an invitation let in just before its end may take to
/// get its key: `PAIRING_EXCHANGE_BUDGET` of `hmux-client`. A key that came
/// after the code was taken back would stay.
const LAST_EXCHANGE: Duration = Duration::from_secs(90);

/// How long a code with an invitation may still give a key, from when it was
/// ready.
pub(super) const INVITED_FOR: Duration = CODE_LIFETIME.saturating_add(LAST_EXCHANGE);

/// How long to wait before taking back a code the last run left open: until it
/// ended, `lives` after `ready`. All of `lives` from now if the clock was set
/// back or a time is missing or nonsense, and never longer. An invitation is
/// not tied to the app, so it goes on after a crash.
///
/// Hmux starts its own five minutes at PairingSession::new, after setup
/// and before printing the payload, by the same clock. The app's 20 s receive
/// timeout starts only after spawn. Counting from receipt covers the whole
/// startup gap. A crash before receipt leaves no upper bound earlier than this
/// restart.
fn recovery_wait(drawn: Option<u64>, ready: Option<u64>, lives: Duration, now: u64) -> Duration {
    let (Some(drawn), Some(ready)) = (drawn, ready) else {
        return lives;
    };
    if drawn == 0 || ready < drawn || now < ready {
        return lives;
    }
    lives.saturating_sub(Duration::from_millis(now - ready))
}

impl OpenCodes {
    pub(super) fn new(directory: &Path) -> Self {
        Self(Kept::new(directory, FILE, "the open pairing codes"))
    }

    /// The devices the codes were drawn for, the oldest first.
    pub(super) fn all(&self) -> Result<Vec<String>, String> {
        self.0.read().map(|listed| listed.device_ids)
    }

    pub(super) fn add(&self, device_id: &str, invite_ssh: bool) -> Result<(), String> {
        self.0.change(|listed| {
            if !listed.device_ids.iter().any(|id| id == device_id) {
                listed.device_ids.push(device_id.to_string());
                listed.drawn_at_ms.insert(device_id.into(), now_ms());
                if !invite_ssh {
                    listed.hub_only.push(device_id.into());
                }
            }
        })
    }

    pub(super) fn recordings(&self) -> Result<Vec<String>, String> {
        self.0.read().map(|listed| listed.recording)
    }

    pub(super) fn recording(&self, id: &str, pending: bool) -> Result<(), String> {
        self.0.change(|listed| {
            listed.recording.retain(|other| other != id);
            if pending {
                listed.recording.push(id.to_owned());
            }
        })
    }

    pub(super) fn invite_started(&self, device_id: &str) -> Result<(), String> {
        self.0.change(|listed| {
            listed.invite_ready_at_ms.insert(device_id.into(), now_ms());
        })
    }

    pub(super) fn has_invite(&self, device_id: &str) -> Result<Option<bool>, String> {
        let listed = self.0.read()?;
        Ok(listed
            .device_ids
            .iter()
            .any(|id| id == device_id)
            .then(|| !listed.hub_only.iter().any(|id| id == device_id)))
    }

    pub(super) fn left_open(&self, now: u64) -> Result<Vec<(String, Duration)>, String> {
        let listed = self.0.read()?;
        Ok(listed
            .device_ids
            .into_iter()
            .map(|id| {
                let drawn = listed.drawn_at_ms.get(&id).copied();
                let (ready, lives) = if listed.hub_only.contains(&id) {
                    (drawn, CODE_LIFETIME)
                } else {
                    let ready = listed.invite_ready_at_ms.get(&id).copied();
                    (ready, INVITED_FOR)
                };
                // A crash mid-start left only the draw time. This start is
                // now an upper bound. Keep it across more short runs. If the
                // write fails this run still waits the whole time.
                if ready.is_none() && drawn.is_some() {
                    let _ = self.0.change(|codes| {
                        if codes.drawn_at_ms.get(&id).copied() == drawn {
                            codes.invite_ready_at_ms.entry(id.clone()).or_insert(now);
                        }
                    });
                }
                (id, recovery_wait(drawn, ready, lives, now))
            })
            .collect())
    }

    pub(super) fn remove(&self, device_id: &str) -> Result<(), String> {
        self.0.change(|listed| {
            listed.device_ids.retain(|id| id != device_id);
            listed.hub_only.retain(|id| id != device_id);
            listed.drawn_at_ms.remove(device_id);
            listed.invite_ready_at_ms.remove(device_id);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_waits_only_for_the_remaining_lifetime() {
        let drawn = 1_800_000_000_000;
        let wait = |ready, now| recovery_wait(Some(drawn), ready, CODE_LIFETIME, now);
        assert_eq!(
            wait(Some(drawn + 500), drawn + 120_000),
            Duration::from_millis(180_500)
        );
        assert_eq!(wait(Some(drawn), drawn + 300_000), Duration::ZERO);
        assert_eq!(wait(Some(drawn), drawn + 600_000), Duration::ZERO);
        assert_eq!(wait(Some(drawn), drawn - 1), CODE_LIFETIME);
        assert_eq!(wait(Some(u64::MAX), drawn), CODE_LIFETIME);
        assert_eq!(
            recovery_wait(None, None, CODE_LIFETIME, drawn),
            CODE_LIFETIME
        );
        // A phone that was let in at the last moment still gets its key.
        let whole = CODE_LIFETIME + LAST_EXCHANGE;
        let invited = |now| recovery_wait(Some(drawn), Some(drawn), whole, now);
        assert_eq!(invited(drawn + 10_000), Duration::from_secs(380));
        assert_eq!(invited(drawn - 1), whole);
        assert_eq!(recovery_wait(Some(drawn), None, whole, drawn), whole);
        assert_eq!(invited(drawn + 300_000), LAST_EXCHANGE);
        assert_eq!(invited(drawn + 390_000), Duration::ZERO);
        // A crash between recording the id and receiving the invitation.
        assert_eq!(wait(None, drawn + 240_000), CODE_LIFETIME);
        // Startup took two minutes. The invitation had five minutes of its own.
        assert_eq!(
            wait(Some(drawn + 120_000), drawn + 300_000),
            Duration::from_secs(120)
        );
    }

    #[test]
    fn a_crash_during_startup_costs_only_one_full_wait() {
        let home = tempfile::tempdir().unwrap();
        let codes = OpenCodes::new(home.path());
        codes.add("phone", true).unwrap();
        let start = now_ms() + 1_000;
        assert_eq!(
            codes.left_open(start).unwrap()[0].1,
            CODE_LIFETIME + LAST_EXCHANGE
        );
        assert_eq!(
            codes.left_open(start + 240_000).unwrap()[0].1,
            Duration::from_secs(60) + LAST_EXCHANGE
        );
    }

    #[test]
    fn repeated_two_minute_runs_take_back_the_code() {
        let home = tempfile::tempdir().unwrap();
        let codes = OpenCodes::new(home.path());
        codes.add("phone", true).unwrap();
        codes.invite_started("phone").unwrap();
        let drawn = now_ms();
        let mut taken_back = None;
        for start in [0, 120_000, 240_000, 360_000] {
            let restarted = OpenCodes::new(home.path());
            for (id, wait) in restarted.left_open(drawn + start).unwrap() {
                if wait <= Duration::from_secs(120) {
                    restarted.remove(&id).unwrap();
                    taken_back = Some(start);
                }
            }
        }
        assert_eq!(taken_back, Some(360_000));
        assert!(codes.all().unwrap().is_empty());
    }

    #[test]
    fn old_files_and_bad_times_keep_every_id_and_old_readers_see_new_codes() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(FILE);
        let codes = OpenCodes::new(home.path());
        std::fs::write(&path, r#"{"deviceIds":["old"]}"#).unwrap();
        assert_eq!(
            codes.left_open(now_ms()).unwrap(),
            [("old".into(), CODE_LIFETIME + LAST_EXCHANGE)]
        );
        codes.add("new", false).unwrap();
        codes.add("new", false).unwrap();
        assert_eq!(codes.has_invite("new").unwrap(), Some(false));
        assert_eq!(codes.has_invite("old").unwrap(), Some(true));
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Old {
            device_ids: Vec<String>,
        }
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            serde_json::from_slice::<Old>(&bytes).unwrap().device_ids,
            ["old", "new"]
        );
        let mut file: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        file["drawnAtMs"]["new"] = serde_json::json!("nonsense");
        std::fs::write(&path, file.to_string()).unwrap();
        assert_eq!(
            codes.left_open(now_ms()).unwrap()[1],
            ("new".into(), CODE_LIFETIME)
        );
        file["drawnAtMs"] = serde_json::json!(false);
        std::fs::write(&path, file.to_string()).unwrap();
        assert_eq!(codes.left_open(now_ms()).unwrap().len(), 2);
        codes.remove("new").unwrap();
        assert_eq!(codes.all().unwrap(), ["old"]);
    }

    #[test]
    fn a_code_stays_until_it_is_settled_also_for_the_next_start() {
        let home = tempfile::tempdir().unwrap();
        let codes = OpenCodes::new(home.path());
        assert_eq!(codes.all().unwrap(), Vec::<String>::new());
        codes.remove("device_a").unwrap();
        assert!(!home.path().join(FILE).exists(), "nothing to write down");

        codes.add("device_a", true).unwrap();
        codes.add("device_b", true).unwrap();
        codes.add("device_a", true).unwrap();
        assert_eq!(
            OpenCodes::new(home.path()).all().unwrap(),
            ["device_a", "device_b"]
        );

        codes.remove("device_a").unwrap();
        assert_eq!(codes.all().unwrap(), ["device_b"]);
    }

    /// No invite starts for a code that could not be written down, so this has
    /// to say so.
    #[test]
    fn a_code_that_cannot_be_written_down_is_an_error() {
        let home = tempfile::tempdir().unwrap();
        assert!(
            OpenCodes::new(&home.path().join("gone"))
                .add("device_a", true)
                .is_err()
        );
    }

    #[test]
    fn a_broken_list_does_not_end_pairing() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(FILE), "{").unwrap();
        let codes = OpenCodes::new(home.path());
        codes.add("device_a", true).unwrap();
        assert_eq!(codes.all().unwrap(), ["device_a"]);
    }
}
