//! The chains kept beside a record: the memory (`held.rs`), the changes
//! sent and not yet answered (`pending.rs`), and the membership log this app
//! verified (`kept_log.rs`). Each is a base, and a journal of what each save
//! changed since, with its own key and its own link in the record.
//!
//! Every save is one link of a chain. Its tag is the chain key's over the
//! record, the link's count, the tag of the link before it and what it
//! holds, and the record keeps the newest count and tag. A chain that does
//! not reach the record's link is not this app's: an older copy, another
//! save at the same count, or a link taken away or moved.
//!
//! - A save appends one line to the journal, then writes the record. A line
//!   the app stopped after, before the record, is read when its seal holds
//!   and it follows the record's link, and the record is caught up: nothing
//!   of it was shown.
//! - Once the journal would grow larger than the base (and 1 MiB), the save
//!   writes the whole memory as the new base instead: a link of the same
//!   chain, which carries its count and the tag it follows, and the journal
//!   goes on from it. So a save writes what one page taught, and the memory
//!   is rewritten only after at least as much was appended.
//! - A tail that is not a link, such as a write cut short, is not read, and
//!   the next save cuts it.

use super::*;

/// The version of the memory's own form. A build that changes it changes
/// the record's version too, so no older build reads a newer memory. Every
/// tag covers it.
const HELD_VERSION: u32 = 1;
const HELD_VERSION_BYTES: [u8; 4] = HELD_VERSION.to_be_bytes();

/// A chain kept beside a record. Each has its own files, its own key and
/// its own link in the record, so clearing one never touches the other.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::team) enum Chain {
    /// What this app remembers of the messages it verified.
    Held,
    /// The changes it signed and sent that the host has not answered: sent
    /// again as they are, never signed anew.
    Pending,
    /// The membership log it verified, where its next reading starts.
    Log,
}

impl Chain {
    /// Every chain, for what drops them all.
    pub(in crate::team) const ALL: [Self; 3] = [Self::Held, Self::Pending, Self::Log];

    /// The generation of its key: one no record reaches. It goes with the
    /// record's other seals.
    fn seal(self) -> u64 {
        match self {
            Self::Held => u64::MAX,
            Self::Pending => u64::MAX - 1,
            Self::Log => u64::MAX - 2,
        }
    }

    /// What every tag of its key is named as: apart from every record's
    /// seal, and from the other chain's tags.
    fn label(self) -> &'static [u8] {
        match self {
            Self::Held => b"dure-team-memory",
            Self::Pending => b"dure-team-pending",
            Self::Log => b"dure-team-log",
        }
    }

    /// Its base and its journal.
    fn paths(self, files: &Files) -> (&Path, &Path) {
        match self {
            Self::Held => (&files.held, &files.journal),
            Self::Pending => (&files.pending, &files.pending_journal),
            Self::Log => (&files.log, &files.log_journal),
        }
    }

    fn mark(self, progress: &Progress) -> &HeldMark {
        match self {
            Self::Held => &progress.held,
            Self::Pending => &progress.pending,
            Self::Log => &progress.log,
        }
    }

    fn mark_mut(self, progress: &mut Progress) -> &mut HeldMark {
        match self {
            Self::Held => &mut progress.held,
            Self::Pending => &mut progress.pending,
            Self::Log => &mut progress.log,
        }
    }

    /// The most its base may hold. The membership log's is small in tests,
    /// so that a test reaches it.
    fn max_base(self) -> u64 {
        match self {
            Self::Log if cfg!(test) => 8 * 1024,
            Self::Held | Self::Pending | Self::Log => MAX_BASE_BYTES,
        }
    }

    /// What a base a stop left half written is named as it begins.
    fn half_written(self) -> &'static str {
        match self {
            Self::Held => ".held.",
            Self::Pending => ".pending.",
            Self::Log => ".log.",
        }
    }
}

/// What a base's and a line's tags are over, besides the link before.
const BASE: &str = "held-base";
const LESSON: &str = "held-lesson";

/// The most a base may hold: the memory with every room full and the
/// longest ids, with room to spare (see the bound's test in `held.rs`).
pub(in crate::team) const MAX_BASE_BYTES: u64 = 64 * 1024 * 1024;

/// The journal is written as the base, rather than grow past this or the
/// base's size.
pub(in crate::team) const MIN_JOURNAL_BYTES: u64 = if cfg!(test) { 8 * 1024 } else { 1024 * 1024 };

/// The most one save's line may hold. A page's lesson is far below it; a
/// save that changed more is written as the base.
pub(in crate::team) const MAX_LESSON_BYTES: u64 = 1024 * 1024;

/// The most a journal is read for: as large as the largest base, and a line.
const MAX_JOURNAL_BYTES: u64 = MAX_BASE_BYTES + MAX_LESSON_BYTES;

/// What one save writes: `lesson`, what changed, as a journal line; `base`,
/// the whole chain, when it is written as the base instead; and `also`, a
/// change to the record's progress in the same write as the link.
pub(in crate::team) struct Saving<'a, B, A> {
    pub(in crate::team) lesson: &'a str,
    pub(in crate::team) base: B,
    pub(in crate::team) also: A,
}

/// A base as it is kept: the whole memory, as the link `counter`.
#[derive(Deserialize, Serialize)]
struct SavedBase {
    version: u32,
    id: String,
    counter: u64,
    /// The tag of the link it follows.
    prev: String,
    held: Box<RawValue>,
    /// Its own tag: the link's.
    seal: String,
}

/// One line of the journal: what one save changed, as the link `counter`.
/// The tag covers the record, so a line is no other record's link.
#[derive(Deserialize, Serialize)]
struct SavedLesson {
    version: u32,
    counter: u64,
    prev: String,
    lesson: Box<RawValue>,
    seal: String,
}

/// A chain's key, kept in the keystore beside the record's seals.
pub(in crate::team) struct HeldKey {
    seal: Seal,
    record: String,
    label: &'static [u8],
}

impl fmt::Debug for HeldKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("HeldKey")
    }
}

impl HeldKey {
    /// What `input` is, as `what` this record's memory names it: 16 bytes
    /// of the key's tag, in hex. Without the key, no file or copy of one says
    /// what a short message said, or whom a direct message is between.
    pub(in crate::team) fn name(&self, what: &str, input: &[u8]) -> String {
        let mut tag = self.seal.tag_parts(
            self.label,
            &[
                &HELD_VERSION_BYTES,
                self.record.as_bytes(),
                what.as_bytes(),
                input,
            ],
        );
        tag.truncate(32);
        tag
    }

    /// `plain`, sealed under a key of this chain's own for what it keeps
    /// whole, with `about` bound to it: what an unsent change says is kept
    /// so that no file or copy of one reads it. A random nonce, then the
    /// sealed bytes, in base64.
    pub(in crate::team) fn seal(&self, about: &[u8], plain: &[u8]) -> Result<String, RecordError> {
        use base64::Engine;
        use ring::aead::{Aad, Nonce, NONCE_LEN};

        let key = self.sealing()?;
        let mut nonce = [0_u8; NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| io("the system's random generator failed"))?;
        let mut sealed = plain.to_vec();
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(self.bound(about)),
            &mut sealed,
        )
        .map_err(|_| RecordError::Invalid("seal"))?;
        let mut kept = nonce.to_vec();
        kept.extend_from_slice(&sealed);
        Ok(base64::engine::general_purpose::STANDARD.encode(kept))
    }

    /// What [`Self::seal`] sealed with `about`; nothing when it is not.
    pub(in crate::team) fn open(&self, about: &[u8], sealed: &str) -> Option<Vec<u8>> {
        use base64::Engine;
        use ring::aead::{Aad, Nonce, NONCE_LEN};

        let key = self.sealing().ok()?;
        let kept = base64::engine::general_purpose::STANDARD
            .decode(sealed)
            .ok()?;
        let (nonce, sealed) = kept.split_at_checked(NONCE_LEN)?;
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let mut sealed = sealed.to_vec();
        let plain = key
            .open_in_place(nonce, Aad::from(self.bound(about)), &mut sealed)
            .ok()?;
        Some(plain.to_vec())
    }

    fn sealing(&self) -> Result<ring::aead::LessSafeKey, RecordError> {
        use ring::aead::{LessSafeKey, UnboundKey, CHACHA20_POLY1305};

        let mut label = self.label.to_vec();
        label.extend_from_slice(b":sealed:");
        label.extend_from_slice(&HELD_VERSION_BYTES);
        let key = self.seal.derive(&label);
        UnboundKey::new(&CHACHA20_POLY1305, key.as_ref())
            .map(LessSafeKey::new)
            .map_err(|_| RecordError::Invalid("seal"))
    }

    /// What a sealed thing is bound to: this record, and `about`.
    fn bound(&self, about: &[u8]) -> Vec<u8> {
        let mut bound = Vec::with_capacity(self.record.len() + about.len() + 8);
        for part in [self.record.as_bytes(), about] {
            bound.extend_from_slice(&(part.len() as u32).to_be_bytes());
            bound.extend_from_slice(part);
        }
        bound
    }

    /// The tag of link `counter`, after `prev`, holding `body` as `what`.
    fn tag(&self, counter: u64, what: &str, prev: &str, body: &str) -> String {
        self.seal.tag_parts(
            self.label,
            &self.link(&counter.to_be_bytes(), what, prev, body),
        )
    }

    fn holds(&self, counter: u64, what: &str, prev: &str, body: &str, tag: &str) -> bool {
        self.seal.holds_parts(
            self.label,
            &self.link(&counter.to_be_bytes(), what, prev, body),
            tag,
        )
    }

    /// What a link's tag is over: the memory's version and record, its
    /// count, what it is, the tag before it, and what it holds.
    fn link<'a>(
        &'a self,
        counter: &'a [u8; 8],
        what: &'a str,
        prev: &'a str,
        body: &'a str,
    ) -> [&'a [u8]; 6] {
        [
            &HELD_VERSION_BYTES,
            self.record.as_bytes(),
            counter,
            what.as_bytes(),
            prev.as_bytes(),
            body.as_bytes(),
        ]
    }
}

/// What one file of the memory is, as its metadata says: another one in
/// its place, or one changed, reads otherwise.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FileStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl FileStamp {
    fn of(path: &Path) -> Result<Option<Self>, RecordError> {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io(error)),
        };
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            (
                metadata.dev(),
                metadata.ino(),
                metadata.ctime(),
                metadata.ctime_nsec(),
            )
        };
        Ok(Some(Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            identity,
        }))
    }
}

/// The memory's two files, as this program last read or wrote them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct HeldStamp([Option<FileStamp>; 2]);

impl HeldStamp {
    fn of(chain: Chain, files: &Files) -> Result<Self, RecordError> {
        let (base, journal) = chain.paths(files);
        Ok(Self([FileStamp::of(base)?, FileStamp::of(journal)?]))
    }
}

/// Where a program's memory stands: the link it reached, and its files as
/// it read or wrote them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(in crate::team) struct HeldAt {
    mark: HeldMark,
    /// Where the journal's links end: a tail past it is cut at the next save.
    end: u64,
    base_bytes: u64,
    stamp: HeldStamp,
}

impl HeldAt {
    /// The link reached.
    #[cfg(test)]
    pub(in crate::team) fn mark(&self) -> &HeldMark {
        &self.mark
    }
}

/// The memory kept beside a record, as read.
#[derive(Debug)]
pub(in crate::team) enum HeldRead {
    /// Its chain reaches the record's link. With no base, the memory starts
    /// empty; each lesson is applied on it in order.
    Held {
        key: HeldKey,
        base: Option<String>,
        lessons: Vec<String>,
        at: HeldAt,
    },
    /// Not this app's memory now. An older copy brought back would bring
    /// back what it had not seen yet, deleted messages too.
    Tampered(HeldAt),
}

/// What the files say, read under a lock.
enum Found {
    Chain {
        key: HeldKey,
        base: Option<String>,
        lessons: Vec<String>,
        at: HeldAt,
        /// One link past the record's.
        ahead: bool,
    },
    /// No save counted, and no key or files that do not hold: nothing was
    /// ever shown from them. Under the write lock they are cleared, and the
    /// key is made if there is none.
    Fresh,
    Tampered(HeldAt),
}

impl Organizations {
    /// The `chain` kept beside `kept`'s record, checked against the record.
    /// One link ahead of it is caught up first, and the key of a chain never
    /// saved is made, each under the write lock.
    pub(in crate::team) fn read_chain(
        &self,
        kept: &Kept,
        chain: Chain,
    ) -> Result<HeldRead, RecordError> {
        {
            let _lock = self.lock(Lock::Read)?;
            match self.find_chain(kept, chain)? {
                Found::Chain {
                    key,
                    base,
                    lessons,
                    at,
                    ahead: false,
                } => {
                    return Ok(HeldRead::Held {
                        key,
                        base,
                        lessons,
                        at,
                    })
                }
                Found::Tampered(at) => return Ok(HeldRead::Tampered(at)),
                Found::Chain { ahead: true, .. } | Found::Fresh => {}
            }
        }
        let _lock = self.lock(Lock::Write)?;
        self.tidy();
        match self.find_chain(kept, chain)? {
            Found::Chain {
                key,
                base,
                lessons,
                at,
                ahead,
            } => {
                if ahead {
                    let current = self.open(&kept.id)?;
                    self.set_mark(current, chain, at.mark.clone())?;
                }
                Ok(HeldRead::Held {
                    key,
                    base,
                    lessons,
                    at,
                })
            }
            Found::Fresh => {
                let files = self.files(&kept.id)?;
                let (base, journal) = chain.paths(&files);
                remove(base)?;
                remove(journal)?;
                sync_directory(&self.directory)?;
                let seal = match Seal::read(&self.keystore, &kept.id, chain.seal()) {
                    Ok(seal) => seal,
                    Err(Unsealed::Broken) => Seal::add(&self.keystore, &kept.id, chain.seal())
                        .map_err(RecordError::Keystore)?,
                    Err(Unsealed::Keystore(error)) => return Err(RecordError::Keystore(error)),
                };
                Ok(HeldRead::Held {
                    key: HeldKey {
                        seal,
                        record: kept.id.clone(),
                        label: chain.label(),
                    },
                    base: None,
                    lessons: Vec::new(),
                    at: HeldAt {
                        stamp: HeldStamp::of(chain, &files)?,
                        ..HeldAt::default()
                    },
                })
            }
            Found::Tampered(at) => Ok(HeldRead::Tampered(at)),
        }
    }

    /// Clears `chain` for a reset: its key goes first, then its link in the
    /// record, then its files, and a new key is made, so nothing tagged
    /// under the old one reads as this chain's. A stop on the way leaves a
    /// chain without its key: while the record counts a save, one that does
    /// not hold, which the reset is made again for; after, one that is
    /// cleared at its next reading. The other chain is never touched.
    pub(in crate::team) fn reset_chain(
        &self,
        kept: &Kept,
        chain: Chain,
    ) -> Result<(), RecordError> {
        let _lock = self.lock(Lock::Write)?;
        self.tidy();
        Seal::remove(&self.keystore, &kept.id, chain.seal()).map_err(RecordError::Keystore)?;
        crash_point("chain key removed");
        let current = self.open(&kept.id)?;
        self.set_mark(current, chain, HeldMark::default())?;
        crash_point("chain reset");
        let files = self.files(&kept.id)?;
        let (base, journal) = chain.paths(&files);
        remove(base)?;
        remove(journal)?;
        sync_directory(&self.directory)?;
        Seal::add(&self.keystore, &kept.id, chain.seal()).map_err(RecordError::Keystore)?;
        Ok(())
    }

    /// Whether the memory's files are no longer as this program read or
    /// wrote them at `at`: another program saved, and they are read again.
    pub(in crate::team) fn chain_changed(
        &self,
        kept: &Kept,
        chain: Chain,
        at: &HeldAt,
    ) -> Result<bool, RecordError> {
        Ok(HeldStamp::of(chain, &self.files(&kept.id)?)? != at.stamp)
    }

    /// Saves `lesson`, what one page changed, as the link after `at`, then
    /// the record's link, under one write lock. Once the journal would grow
    /// past the base, `base`, the whole memory, is written as the link
    /// instead. Refused as `Stale` when the record or the files are not as
    /// they were at `at`: another program saved since. A record that is gone
    /// gets no memory.
    #[cfg(test)]
    pub(in crate::team) fn save_chain(
        &self,
        kept: &Kept,
        chain: Chain,
        key: &HeldKey,
        at: &HeldAt,
        lesson: &str,
        base: impl FnOnce() -> Result<String, RecordError>,
    ) -> Result<HeldAt, RecordError> {
        let saving = Saving {
            lesson,
            base,
            also: |_: &mut Progress| (),
        };
        self.save_chain_with(kept, chain, key, at, saving)
    }

    /// As [`Self::save_chain`], and `saving.also` changes the record's
    /// progress in the same write as the link: what a reading saw goes with
    /// the log it read, and no stop leaves them apart.
    pub(in crate::team) fn save_chain_with<B, A>(
        &self,
        kept: &Kept,
        chain: Chain,
        key: &HeldKey,
        at: &HeldAt,
        saving: Saving<'_, B, A>,
    ) -> Result<HeldAt, RecordError>
    where
        B: FnOnce() -> Result<String, RecordError>,
        A: FnOnce(&mut Progress),
    {
        let Saving { lesson, base, also } = saving;
        let _lock = self.lock(Lock::Write)?;
        self.tidy();
        let current = self.open(&kept.id)?;
        let files = self.files(&kept.id)?;
        let (base_path, journal) = chain.paths(&files);
        if chain.mark(&current.joined.progress) != &at.mark
            || HeldStamp::of(chain, &files)? != at.stamp
        {
            return Err(RecordError::Stale);
        }
        let counter = at.mark.count + 1;
        let prev = at.mark.tag.clone();
        let tag = key.tag(counter, LESSON, &prev, lesson);
        let mut line = serde_json::to_vec(&SavedLesson {
            version: HELD_VERSION,
            counter,
            prev: prev.clone(),
            lesson: RawValue::from_string(lesson.to_owned()).map_err(io)?,
            seal: tag.clone(),
        })
        .map_err(io)?;
        line.push(b'\n');
        let line_bytes = line.len() as u64;
        // A line past its bound, or a journal that would outgrow the base:
        // the whole memory goes as the base instead.
        let compact = line_bytes > MAX_LESSON_BYTES
            || at.end + line_bytes > MIN_JOURNAL_BYTES.max(at.base_bytes);
        let (tag, end, base_bytes) = if compact {
            let body = base()?;
            let tag = key.tag(counter, BASE, &prev, &body);
            let bytes = serde_json::to_vec(&SavedBase {
                version: HELD_VERSION,
                id: kept.id.clone(),
                counter,
                prev,
                held: RawValue::from_string(body).map_err(io)?,
                seal: tag.clone(),
            })
            .map_err(io)?;
            if bytes.len() as u64 > chain.max_base() {
                return Err(RecordError::Invalid("size"));
            }
            self.replace_base(chain, base_path, &bytes)?;
            (tag, 0, bytes.len() as u64)
        } else {
            append(journal, at.end, &line)?;
            if at.end == 0 {
                sync_directory(&self.directory)?;
            }
            (tag, at.end + line_bytes, at.base_bytes)
        };
        crash_point("held saved");
        let mark = HeldMark {
            count: counter,
            tag,
        };
        self.set_mark_with(current, chain, mark.clone(), also)?;
        if compact {
            crash_point("held compacted");
            // The base holds these lines now. One left is no link after it,
            // and the next save cuts it.
            let _ = truncate(journal);
        }
        Ok(HeldAt {
            mark,
            end,
            base_bytes,
            stamp: HeldStamp::of(chain, &files)?,
        })
    }

    /// Reads a chain's files against the record, under a lock.
    fn find_chain(&self, kept: &Kept, chain: Chain) -> Result<Found, RecordError> {
        let mark = chain.mark(&self.open(&kept.id)?.joined.progress).clone();
        let files = self.files(&kept.id)?;
        let (base_path, journal_path) = chain.paths(&files);
        let stamp = HeldStamp::of(chain, &files)?;
        // Before any save is counted, nothing was shown from what lies there:
        // it is cleared, not taken as tampered.
        let tampered = || {
            Ok(if mark.count == 0 {
                Found::Fresh
            } else {
                Found::Tampered(HeldAt {
                    stamp,
                    ..HeldAt::default()
                })
            })
        };
        let key = match Seal::read(&self.keystore, &kept.id, chain.seal()) {
            Ok(seal) => HeldKey {
                seal,
                record: kept.id.clone(),
                label: chain.label(),
            },
            Err(Unsealed::Broken) => return tampered(),
            Err(Unsealed::Keystore(error)) => return Err(RecordError::Keystore(error)),
        };
        // The newest link read, and the one before it.
        let mut link = HeldMark::default();
        let mut before = HeldMark::default();
        let mut base = None;
        let mut base_bytes = 0;
        if let Some(bytes) = read_if_there(base_path, chain.max_base())? {
            let Ok(saved) = serde_json::from_slice::<SavedBase>(&bytes) else {
                return tampered();
            };
            // Another version's is not read: a build that writes one also
            // writes a record this build does not read.
            if saved.version != HELD_VERSION
                || saved.id != kept.id
                || saved.counter == 0
                || !key.holds(
                    saved.counter,
                    BASE,
                    &saved.prev,
                    saved.held.get(),
                    &saved.seal,
                )
            {
                return tampered();
            }
            before = HeldMark {
                count: saved.counter - 1,
                tag: saved.prev,
            };
            link = HeldMark {
                count: saved.counter,
                tag: saved.seal,
            };
            base_bytes = bytes.len() as u64;
            base = Some(saved.held.get().to_owned());
        }
        let journal = read_if_there(journal_path, MAX_JOURNAL_BYTES)?.unwrap_or_default();
        let mut lessons = Vec::new();
        let (mut offset, mut end) = (0, 0);
        for line in journal.split_inclusive(|byte| *byte == b'\n') {
            offset += line.len() as u64;
            // A line cut short, or one that is not the next link: nothing
            // after it is read.
            let Some(line) = line.strip_suffix(b"\n") else {
                break;
            };
            let Ok(saved) = serde_json::from_slice::<SavedLesson>(line) else {
                break;
            };
            if saved.version != HELD_VERSION
                || saved.counter != link.count + 1
                || saved.prev != link.tag
                || !key.holds(
                    saved.counter,
                    LESSON,
                    &saved.prev,
                    saved.lesson.get(),
                    &saved.seal,
                )
            {
                break;
            }
            before = std::mem::replace(
                &mut link,
                HeldMark {
                    count: saved.counter,
                    tag: saved.seal,
                },
            );
            lessons.push(saved.lesson.get().to_owned());
            end = offset;
        }
        // The record's link, or the one before the newest when a save stopped
        // between the memory and the record. Anything else is not this app's.
        let ahead = if link == mark {
            false
        } else if before == mark && link.count == mark.count + 1 {
            true
        } else {
            return tampered();
        };
        Ok(Found::Chain {
            key,
            base,
            lessons,
            at: HeldAt {
                mark: link,
                end,
                base_bytes,
                stamp,
            },
            ahead,
        })
    }

    /// Writes the record with `chain`'s link `mark`.
    fn set_mark(&self, current: Kept, chain: Chain, mark: HeldMark) -> Result<(), RecordError> {
        self.set_mark_with(current, chain, mark, |_| ())
    }

    /// The same, with `also`'s change to the progress in the same write.
    fn set_mark_with(
        &self,
        current: Kept,
        chain: Chain,
        mark: HeldMark,
        also: impl FnOnce(&mut Progress),
    ) -> Result<(), RecordError> {
        let mut joined = current.joined;
        *chain.mark_mut(&mut joined.progress) = mark;
        also(&mut joined.progress);
        let next = next(current.id, current.generation + 1, &joined)?;
        self.write(&Record::of(&next), State::Kept, current.generation)?;
        self.place(&Record::of(&next));
        Ok(())
    }

    /// Writes a base beside its place and renames it over it. One a stop
    /// left beside it before goes first: under the write lock, no other
    /// program is writing one.
    fn replace_base(&self, chain: Chain, path: &Path, bytes: &[u8]) -> Result<(), RecordError> {
        for entry in std::fs::read_dir(&self.directory).map_err(io)? {
            let name = entry.map_err(io)?.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(chain.half_written()) && name.ends_with(".tmp") {
                remove(&self.directory.join(&*name))?;
            }
        }
        let mut file = tempfile::Builder::new()
            .prefix(chain.half_written())
            .suffix(".tmp")
            .tempfile_in(&self.directory)
            .map_err(io)?;
        file.write_all(bytes)
            .and_then(|()| file.as_file().sync_all())
            .map_err(io)?;
        file.persist(path).map_err(|error| io(error.error))?;
        sync_directory(&self.directory)
    }
}

/// Deletes a forgotten record's chains: their files, a base a stop left half
/// written, then their keys.
pub(super) fn drop_chains(
    keystore: &Keystore,
    directory: &Path,
    files: &Files,
    id: &str,
) -> Result<(), RecordError> {
    for chain in Chain::ALL {
        let (base, journal) = chain.paths(files);
        remove(base)?;
        remove(journal)?;
        // Under the write lock, no other program is writing one.
        for entry in std::fs::read_dir(directory).map_err(io)? {
            let name = entry.map_err(io)?.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(chain.half_written()) && name.ends_with(".tmp") {
                remove(&directory.join(&*name))?;
            }
        }
        Seal::remove(keystore, id, chain.seal()).map_err(RecordError::Keystore)?;
    }
    Ok(())
}

/// A file of the memory, or nothing when there is none.
fn read_if_there(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, RecordError> {
    match read_bounded(path, limit) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        // Not read now: read again at the next call.
        Err(error) => Err(io(error)),
    }
}

/// Opens the journal to write, never through a link or into a pipe.
fn open_journal(path: &Path, create: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .mode(0o600);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(file)
}

/// Writes `line` at `end`, cutting what follows: a tail that is no link.
fn append(path: &Path, end: u64, line: &[u8]) -> Result<(), RecordError> {
    use std::io::{Seek, SeekFrom};

    let mut file = open_journal(path, true).map_err(io)?;
    file.set_len(end)
        .and_then(|()| file.seek(SeekFrom::Start(end)))
        .and_then(|_| file.write_all(line))
        .and_then(|()| file.sync_all())
        .map_err(io)
}

/// Empties the journal, when there is one.
fn truncate(path: &Path) -> Result<(), RecordError> {
    match open_journal(path, false) {
        Ok(file) => file.set_len(0).and_then(|()| file.sync_all()).map_err(io),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::team::keystore::test_file_store;

    #[test]
    fn a_lines_tag_is_no_bases_and_no_name() {
        let (_home, keystore) = test_file_store();
        let key = HeldKey {
            seal: Seal::add(&keystore, "record", Chain::Held.seal()).unwrap(),
            record: "record".into(),
            label: Chain::Held.label(),
        };
        let tag = key.tag(1, LESSON, "", "{}");
        assert!(key.holds(1, LESSON, "", "{}", &tag));
        assert!(!key.holds(1, BASE, "", "{}", &tag));
        assert!(!key.holds(2, LESSON, "", "{}", &tag));
        // Nor is it a record's seal over the same, or another record's.
        let other = HeldKey {
            seal: Seal::read(&keystore, "record", Chain::Held.seal()).unwrap(),
            record: "other".into(),
            label: Chain::Held.label(),
        };
        assert!(!other.holds(1, LESSON, "", "{}", &tag));
        assert_ne!(key.name(LESSON, b"{}"), tag[..32]);
    }
}
