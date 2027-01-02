//! Taking what looks like a secret out of an agent's text.
//!
//! This is hygiene, not a defense. It catches the accident: a key pasted
//! into an answer, a token in a quoted command. It does not stop an agent
//! that was talked into leaking something in another form. A person's own
//! text is never rewritten.
//!
//! What counts as a secret is a table ([`PATTERNS`]). `testdata/
//! redaction-v1.json` is the contract of what the table does.

/// What stands where something was taken out.
pub const REDACTED: &str = "[redacted]";

/// A text with what looked like a secret taken out, and the kinds of thing
/// that were found in it, each once, in the order they were met.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Redacted {
    pub text: String,
    pub found: Vec<&'static str>,
}

/// How one kind of secret is recognized where it begins.
enum Find {
    /// A known prefix and then at least `min` more characters of a token.
    /// All of it goes.
    Prefixed { prefix: &'static str, min: usize },
    /// Three runs of token characters joined by dots, the first beginning
    /// as a signed token does. All of it goes.
    SignedToken,
    /// The word `Bearer` and a credential. The credential goes.
    Bearer,
    /// An `Authorization` header, or `Proxy-Authorization`, and its value:
    /// a credential, after the word of its scheme when it has one. The
    /// credential goes.
    Authorization,
    /// A private key block, from its first line to its last, or to the end
    /// of the text when it is cut off. All of it goes.
    KeyBlock,
    /// An address with a name and a password before its host. The password
    /// goes.
    UrlPassword,
    /// A name that says it holds a secret, and the value it is given. The
    /// value goes, and whatever other secret begins within it goes whole.
    Assigned,
    /// A link of one scheme. All of it goes.
    Link { scheme: &'static str },
}

struct Pattern {
    kind: &'static str,
    find: Find,
}

const fn prefixed(kind: &'static str, prefix: &'static str, min: usize) -> Pattern {
    Pattern {
        kind,
        find: Find::Prefixed { prefix, min },
    }
}

/// Every kind of secret looked for, in the order they are tried at each
/// place. What says most about what it found comes first.
const PATTERNS: &[Pattern] = &[
    Pattern {
        kind: "private_key",
        find: Find::KeyBlock,
    },
    Pattern {
        kind: "invite",
        find: Find::Link {
            scheme: "dure-team:",
        },
    },
    Pattern {
        kind: "credentialed_url",
        find: Find::UrlPassword,
    },
    Pattern {
        kind: "token",
        find: Find::Authorization,
    },
    Pattern {
        kind: "token",
        find: Find::Bearer,
    },
    Pattern {
        kind: "token",
        find: Find::SignedToken,
    },
    prefixed("key", "sk-", 20),
    prefixed("key", "AKIA", 16),
    prefixed("key", "ASIA", 16),
    prefixed("key", "AIza", 30),
    prefixed("token", "ghp_", 20),
    prefixed("token", "gho_", 20),
    prefixed("token", "ghu_", 20),
    prefixed("token", "ghs_", 20),
    prefixed("token", "ghr_", 20),
    prefixed("token", "github_pat_", 20),
    prefixed("token", "glpat-", 20),
    prefixed("token", "xoxb-", 20),
    prefixed("token", "xoxp-", 20),
    prefixed("token", "xoxa-", 20),
    prefixed("token", "xoxs-", 20),
    prefixed("token", "npm_", 30),
    prefixed("token", "hf_", 30),
    Pattern {
        kind: "secret_assignment",
        find: Find::Assigned,
    },
];

/// What a name ends with when it says it holds a secret, once its case and
/// its `_`, `-` and `.` are taken away. `max_tokens` and `token_count` end
/// with none of them.
const SECRET_NAMES: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "apikey",
    "accesskey",
    "privatekey",
    "secretkey",
];

/// The shortest value of a secret name that is taken out, and the shortest
/// credential after `Bearer` or in an `Authorization` header.
const MIN_VALUE: usize = 8;
const MIN_BEARER: usize = 12;
/// The shortest run of each part of a signed token.
const MIN_SIGNED_PART: usize = 4;
/// The longest name looked at, the longest scheme of an address, and the
/// longest label of a key block.
const MAX_NAME: usize = 64;
const MAX_SCHEME: usize = 16;
const MAX_LABEL: usize = 64;
/// How much of a bare value in prose is looked at for what a secret has and
/// a word has not.
const MAX_LOOK: usize = 128;

/// How a key block begins.
const BLOCK: &str = "-----BEGIN ";

/// How many times a text is read through at most.
pub const MAX_PASSES: usize = 4;

/// Takes out of `text` everything the table recognizes.
///
/// What is taken out can leave what stood beside it reading as a secret:
/// a credential that ran on into a value, a key behind a written-out tab.
/// So the result is read through again until a reading finds nothing, at
/// most [`MAX_PASSES`] times. Redacting what this returned then finds
/// nothing more. A text made to need more readings than that is the one
/// exception: redacting it again goes on from there, and only ever takes
/// more.
pub fn redact(text: &str) -> Redacted {
    let mut redacted = Redacted {
        text: text.to_string(),
        found: Vec::new(),
    };
    for _ in 0..MAX_PASSES {
        let reading = read_through(&redacted.text);
        if reading.found.is_empty() {
            break;
        }
        for kind in reading.found {
            if !redacted.found.contains(&kind) {
                redacted.found.push(kind);
            }
        }
        redacted.text = reading.text;
    }
    redacted
}

/// Whether `text` holds a secret of a known format: a key block, a token or
/// key by its prefix, a credential behind `Bearer` or `Authorization`, an
/// address with a password. What a name that says it holds a secret is given
/// is not asked: it may as well be a path or a commit, which is no reason to
/// stop anyone (#2877). Nor is a variable that stands where a secret would:
/// `Bearer $TOKEN`, `https://me:$PASSWORD@host`.
pub fn holds_known_key(text: &str) -> bool {
    known_keys(text).next().is_some()
}

/// The same recognized credentials, for removing whole blocks from outbound text.
pub fn known_keys(text: &str) -> impl Iterator<Item = &str> {
    let bytes = text.as_bytes();
    let known = PATTERNS
        .iter()
        .filter(|pattern| !matches!(pattern.find, Find::Assigned));
    (0..bytes.len())
        .filter(move |at| text.is_char_boundary(*at) && may_begin(bytes, *at))
        .filter_map(move |at| {
            known.clone().find_map(|pattern| {
                let (from, to) = pattern.find.at(text, at)?;
                (bytes[from] != b'$').then(|| &text[from..to])
            })
        })
}

/// Returns non-overlapping `(from, to)` byte spans of every secret recognized
/// by [`PATTERNS`] in `text`, skipping only existing `[redacted]` markers
/// outside private key blocks.
///
/// Locates key-block byte ranges on the complete unmodified text so splitting
/// on `[redacted]` only happens outside key blocks. That keeps text immediately
/// before a key block (such as `token=abc123-----BEGIN PRIVATE KEY-----`) in
/// the same scan while preventing a `[redacted]` marker inside a key block
/// header (such as `Comment: [redacted]`) from cutting the key block short.
pub fn find_spans(text: &str) -> Vec<(usize, usize)> {
    let mut key_blocks = Vec::new();
    let mut scan = 0;
    while let Some(rel) = text[scan..].find(BLOCK) {
        let at = scan + rel;
        if let Some((from, to)) = Find::KeyBlock.at(text, at) {
            key_blocks.push((from, to));
            scan = to;
        } else {
            scan = at + BLOCK.len();
        }
    }

    let mut spans = Vec::new();
    let mut start = 0;
    let mut search = 0;
    while let Some(rel) = text[search..].find(REDACTED) {
        let at = search + rel;
        let inside_key_block = key_blocks
            .iter()
            .any(|&(kb_start, kb_end)| at >= kb_start && at < kb_end);
        if inside_key_block {
            search = at + REDACTED.len();
            continue;
        }
        collect_spans(&text[start..at], start, &mut spans);
        start = at + REDACTED.len();
        search = start;
    }
    collect_spans(&text[start..], start, &mut spans);
    spans
}

fn collect_spans(part: &str, base: usize, spans: &mut Vec<(usize, usize)>) {
    let bytes = part.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let hit = may_begin(bytes, at)
            .then(|| {
                PATTERNS
                    .iter()
                    .find_map(|pattern| pattern.find.at(part, at))
            })
            .flatten();
        match hit {
            Some((from, to)) => {
                collect_spans(&part[at..from], base + at, spans);
                spans.push((base + from, base + to));
                at = to;
            }
            None => {
                let next = part[at..]
                    .chars()
                    .next()
                    .map_or(1, |character| character.len_utf8());
                at += next;
            }
        }
    }
}

/// Writes `text` redacted, for a serialized field whose words can quote a
/// secret the code did not write, such as a command's own error output:
/// `#[serde(serialize_with = "dure_team::redact::serialize_redacted")]`.
pub fn serialize_redacted<S: serde::Serializer>(
    text: &str,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&redact(text).text)
}

/// One reading of `text`. What already stands for a secret is no part of
/// one: nothing is read across it, and what follows it begins anew. So a
/// secret beside one that was taken out before goes all the same, and
/// nothing is read to its end only to find that it holds one. What
/// follows something this reading takes out begins anew in the next.
fn read_through(text: &str) -> Redacted {
    let mut out = "".to_string();
    out.reserve(text.len());
    let mut found = Vec::new();
    for (nth, part) in text.split(REDACTED).enumerate() {
        if nth > 0 {
            out.push_str(REDACTED);
        }
        read(part, &mut out, &mut found);
    }
    Redacted { text: out, found }
}

/// Reads `part`, which holds nothing that stands for a secret, into `out`.
fn read(part: &str, out: &mut String, found: &mut Vec<&'static str>) {
    let bytes = part.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let hit = may_begin(bytes, at)
            .then(|| {
                PATTERNS
                    .iter()
                    .find_map(|pattern| Some((pattern.kind, pattern.find.at(part, at)?)))
            })
            .flatten();
        match hit {
            Some((kind, (from, to))) => {
                // What is kept of it, up to what is taken out, is read
                // through like any text: a token before a password, or in
                // the name a secret is given to, goes too. It is shorter
                // than what it is part of and cannot be taken for it
                // again, so this ends.
                read(&part[at..from], out, found);
                out.push_str(REDACTED);
                found.push(kind);
                at = to;
            }
            None => {
                let next = part[at..]
                    .chars()
                    .next()
                    .map_or(1, |character| character.len_utf8());
                out.push_str(&part[at..at + next]);
                at += next;
            }
        }
    }
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_token(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn is_blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t')
}

/// The credential that begins at `start`, if one does: a run of what a
/// token or its encoding holds, long enough and reading as made.
fn credential(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    let end = run(bytes, start, |byte| {
        is_token(byte) || matches!(byte, b'.' | b'~' | b'+' | b'/' | b'=')
    });
    (end - start >= MIN_BEARER && looks_made(&bytes[start..end])).then_some((start, end))
}

/// Whether a written-out line break or tab ends just before `at`: the
/// two characters `\n`, `\r` or `\t`, as text quoted in a document has
/// them. What follows one begins a word as what follows a real one does.
fn after_escape(bytes: &[u8], at: usize) -> bool {
    at >= 2 && bytes[at - 2] == b'\\' && matches!(bytes[at - 1], b'n' | b'r' | b't')
}

/// Whether a secret may begin at `at`. It begins where a word begins:
/// `task-force` holds no key. A key block begins wherever it says so.
fn may_begin(bytes: &[u8], at: usize) -> bool {
    begins_word(bytes, at) || bytes[at..].starts_with(BLOCK.as_bytes())
}

/// Whether a word begins at `at`: no letter, digit or `_` comes before it.
fn begins_word(bytes: &[u8], at: usize) -> bool {
    at == 0 || !is_word(bytes[at - 1]) || after_escape(bytes, at)
}

/// Whether a token begins at `at`: no byte of a token comes before it. A
/// key is looked for where a token begins, not at every `-` inside one, so
/// a long run of them is read once.
fn begins_token(bytes: &[u8], at: usize) -> bool {
    at == 0 || !is_token(bytes[at - 1]) || after_escape(bytes, at)
}

/// Whether a run reads as made by a machine rather than written by
/// someone. It does when it holds a digit, or a capital after a small
/// letter, or capitals with no small letter and no `_` or `-` between
/// them: a constant's name has those, a key has not.
///
/// `npm_config_strict_peer_dependencies`, `sk-learn-is-a-library`,
/// `ASIA_PACIFIC_REGION` and `authentication.` do none of these.
fn looks_made(bytes: &[u8]) -> bool {
    let any = |test: fn(&u8) -> bool| bytes.iter().any(test);
    let capitals = any(u8::is_ascii_uppercase)
        && !any(u8::is_ascii_lowercase)
        && !any(|byte| matches!(byte, b'_' | b'-'));
    capitals || is_mixed(bytes)
}

/// Whether a run has a digit, or a capital behind a small letter. What its
/// beginning has of it, the whole has.
fn is_mixed(bytes: &[u8]) -> bool {
    let camel = |pair: &[u8]| pair[0].is_ascii_lowercase() && pair[1].is_ascii_uppercase();
    bytes.iter().any(u8::is_ascii_digit) || bytes.windows(2).any(camel)
}

/// Where the run of bytes `allowed` lets through ends, from `from`.
fn run(bytes: &[u8], from: usize, allowed: impl Fn(u8) -> bool) -> usize {
    run_within(bytes, from, bytes.len(), allowed)
}

/// Where the run of bytes `allowed` lets through ends, from `from`, read
/// no further than `most` bytes on. A name or a scheme longer than any
/// that is looked for is not read to its end to find that out.
fn run_within(bytes: &[u8], from: usize, most: usize, allowed: impl Fn(u8) -> bool) -> usize {
    let from = from.min(bytes.len());
    let length = bytes[from..]
        .iter()
        .take(most)
        .take_while(|byte| allowed(**byte))
        .count();
    count(length);
    from + length
}

/// Where `needle` first stands in `text`, from `from`.
fn find(text: &str, from: usize, needle: &str) -> Option<usize> {
    let found = text[from..].find(needle);
    count(found.unwrap_or(text.len() - from));
    Some(from + found?)
}

/// Counts what is read, for the test that holds how much that is.
fn count(_read: usize) {
    #[cfg(test)]
    tests::READ.with(|read| read.set(read.get() + _read));
}

/// What encloses a value.
#[derive(Clone, Copy)]
struct Quote {
    byte: u8,
    /// Whether it is written `\"`, as in a document that is quoted itself.
    escaped: bool,
}

/// What a name that says it holds a secret is given.
struct Given {
    /// Where the value begins.
    value: usize,
    quote: Option<Quote>,
    /// Whether it may as well be prose about the name, as behind a bold name
    /// or one in a code span. Then a bare value counts only when it reads as
    /// made ([`looks_made`]), a long one by its beginning ([`is_mixed`]).
    prose: bool,
}

fn is_quote(byte: u8) -> bool {
    matches!(byte, b'"' | b'\'' | b'`')
}

/// Whether a link or an address ends at this byte: at a space, at what
/// encloses it, or at what divides it from what is listed beside it.
fn ends_field(byte: u8) -> bool {
    byte.is_ascii_whitespace()
        || is_quote(byte)
        || matches!(byte, b'\\' | b',' | b';' | b'<' | b'>')
}

/// What a name at `at` is given, when the name says that it holds a secret.
fn given(text: &str, at: usize) -> Option<Given> {
    let bytes = text.as_bytes();
    let name = run_within(bytes, at, MAX_NAME + 1, |byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')
    });
    if name - at > MAX_NAME || !names_a_secret(&text[at..name]) {
        return None;
    }
    let blank = |byte| matches!(byte, b' ' | b'\t');
    // `"password": …`, `\"password\": …`, `["password"] = …` and
    // `**Password**: …` end what their name stands in first.
    let closed = run_within(bytes, name, 3, |byte| {
        is_quote(byte) || matches!(byte, b'*' | b'\\' | b']')
    });
    let closing = &bytes[name..closed];
    let quoted = closing.iter().any(|byte| matches!(byte, b'"' | b'\''));
    if closing.contains(&b']') && !quoted {
        return None;
    }
    let sign = run(bytes, closed, blank);
    let twice = matches!(
        (bytes.get(sign), bytes.get(sign + 1)),
        (Some(b'='), Some(b'>')) | (Some(b':'), Some(b'='))
    );
    let behind = match bytes.get(sign) {
        Some(b'=' | b':') => sign + 1 + usize::from(twice),
        _ => return None,
    };
    // `token == other` compares. Without a space it reads as a value.
    let equals = run_within(bytes, sign, 3, |byte| byte == b'=');
    if equals - sign > 1 && (sign > closed || bytes.get(equals).copied().is_none_or(blank)) {
        return None;
    }
    // `**Password:** …`
    let bold = run_within(bytes, behind, 2, |byte| byte == b'*' && bytes[sign] == b':');
    let next = run(bytes, bold, blank);
    let prose = bold > behind || closing.iter().any(|byte| matches!(byte, b'*' | b'`'));

    let escaped = bytes.get(next) == Some(&b'\\');
    let opens = next + usize::from(escaped);
    let quote = bytes.get(opens).copied().filter(|byte| is_quote(*byte));
    // `config["password"] = read(line)` is code.
    if closing.contains(&b']') && quote.is_none() {
        return None;
    }
    // `token := read(line)` and `token => check(token)` are code, and so is a
    // match arm that gives a text. With a space beside it, such a sign gives a
    // secret only when that is quoted, and `=>` only to a name that is.
    if twice && (sign > closed || next > behind) {
        // `:password => "…"`, and not `Error::BadPassword => "…"`.
        let symbol = bytes[..at].ends_with(b":") && !bytes[..at].ends_with(b"::");
        let quoted_name = quoted || symbol;
        if quote.is_none() || bytes[sign] == b'=' && !quoted_name {
            return None;
        }
    }
    let Some(byte) = quote else {
        return Some(Given {
            value: next,
            quote: None,
            prose,
        });
    };
    // In "`KEY=` is read" the quote behind the sign closes what stands before
    // the name, and nothing is given.
    let enclosed = at > 0 && bytes[at - 1] == byte;
    if enclosed && name == closed && next == behind {
        return None;
    }
    // Two quotes are an empty text, and three open a long one. Two
    // backquotes open a code span.
    let value = run_within(bytes, opens, 3, |next| next == byte);
    if value - opens == 2 && byte != b'`' {
        return None;
    }
    Some(Given {
        value,
        quote: Some(Quote { byte, escaped }),
        prose,
    })
}

/// Where a value ends that begins at `from`, and whether it is closed there:
/// a bare one ends at the next space, and a quoted one at its closing quote,
/// or at the end of the line without one. A quote that is written `\"` is
/// part of the value, unless it was opened with one.
fn value_end(bytes: &[u8], from: usize, quote: Option<Quote>) -> (usize, bool) {
    let Some(Quote { byte, escaped }) = quote else {
        let end = run(bytes, from, |byte| !byte.is_ascii_whitespace());
        return (end, false);
    };
    let mut end = from;
    loop {
        end = run(bytes, end, |next| {
            next != byte && !matches!(next, b'\n' | b'\\')
        });
        match (bytes.get(end), bytes.get(end + 1)) {
            (Some(b'\\'), Some(next)) if escaped && *next == byte => return (end, true),
            (Some(b'\\'), Some(next)) if *next != b'\n' => end += 2,
            (Some(b'\\'), _) => end += 1,
            (found, _) => return (end, found == Some(&byte)),
        }
    }
}

/// Where a value from `from` to `end` really ends. A secret that begins
/// within it may end behind it. Cut in two, its first half would go and
/// nothing would recognize the second.
///
/// - A key block does so wherever it begins: it goes on over many lines, each
///   in quotes of its own or not.
/// - What is given to a second name does so when its value begins behind the
///   first: `{"token": {"password": …`. So does one whose opening quote was
///   taken for the end of a value that is not closed.
/// - Anything else does so only in a value that nothing closes. What a quote
///   closes ends there, and what stands behind it is read on its own.
fn reaches(text: &str, from: usize, mut end: usize, closed: bool) -> usize {
    let bytes = text.as_bytes();
    let mut at = from;
    while at < end {
        if !text.is_char_boundary(at) || !may_begin(bytes, at) {
            at += 1;
        } else if let Some((_, to)) = Find::KeyBlock.at(text, at) {
            end = end.max(to);
            at = to;
        } else if let Some(Given { value, quote, .. }) = given(text, at) {
            // A bare value within this one ends with it, or before. What is
            // given is looked through in its turn.
            if value >= end || quote.is_some() && !closed {
                end = end.max(value_end(bytes, value, quote).0);
            }
            at = value;
        } else if closed {
            // Nothing here is passed over whole: a token without its closing
            // quote runs into the next name, and what that is given counts.
            at += 1;
        } else if let Some(to) = whole(text, at) {
            end = end.max(to);
            at = to;
        } else {
            at += 1;
        }
    }
    end
}

/// Where a secret ends that begins at `at` and is not given to a name.
fn whole(text: &str, at: usize) -> Option<usize> {
    PATTERNS
        .iter()
        .filter(|pattern| !matches!(pattern.find, Find::Assigned))
        .find_map(|pattern| pattern.find.at(text, at))
        .map(|(_, to)| to)
}

impl Find {
    /// The bytes to take out, when this kind of secret begins at `at`.
    /// Whatever of it lies before them is kept. `text` holds nothing that
    /// stands for a secret ([`read`]).
    fn at(&self, text: &str, at: usize) -> Option<(usize, usize)> {
        let bytes = text.as_bytes();
        let rest = &text[at..];
        match self {
            Self::Prefixed { prefix, min } => {
                // Nothing is read on from a place the prefix is not at, or
                // from inside a token.
                if !rest.starts_with(prefix) || !begins_token(bytes, at) {
                    return None;
                }
                let body = at + prefix.len();
                let end = run(bytes, body, is_token);
                (end - body >= *min && looks_made(&bytes[body..end])).then_some((at, end))
            }
            Self::SignedToken => {
                if !rest.starts_with("eyJ") || !begins_token(bytes, at) {
                    return None;
                }
                let mut end = at;
                for part in 0..3 {
                    let start = if part == 0 { at } else { end + 1 };
                    if part > 0 && bytes.get(end) != Some(&b'.') {
                        return None;
                    }
                    end = run(bytes, start.min(bytes.len()), is_token);
                    if end - start < MIN_SIGNED_PART {
                        return None;
                    }
                }
                Some((at, end))
            }
            Self::Bearer => {
                let word = b"bearer";
                let after = at + word.len();
                if !bytes
                    .get(at..after)
                    .is_some_and(|start| start.eq_ignore_ascii_case(word))
                {
                    return None;
                }
                let start = run(bytes, after, is_blank);
                // The word alone, or as part of another, names nothing:
                // nothing is read on from it.
                if start == after {
                    return None;
                }
                credential(bytes, start)
            }
            Self::Authorization => {
                let word = b"authorization";
                let after = at + word.len();
                if !bytes
                    .get(at..after)
                    .is_some_and(|start| start.eq_ignore_ascii_case(word))
                {
                    return None;
                }
                // `Authorization: …`, `"Authorization": "…"` or
                // `authorization=…`; the word in a sentence gives nothing.
                let named = run(bytes, run_within(bytes, after, 1, is_quote), is_blank);
                if !matches!(bytes.get(named), Some(b':' | b'=')) {
                    return None;
                }
                let value = run(bytes, named + 1, |byte| is_blank(byte) || is_quote(byte));
                let scheme = run_within(bytes, value, MAX_NAME, |byte| byte.is_ascii_alphabetic());
                let after_scheme = run(bytes, scheme, is_blank);
                credential(
                    bytes,
                    if scheme > value && after_scheme > scheme {
                        after_scheme
                    } else {
                        value
                    },
                )
            }
            Self::KeyBlock => {
                if !rest.starts_with(BLOCK) {
                    return None;
                }
                let from = at + BLOCK.len();
                // `PRIVATE KEY`, `RSA PRIVATE KEY`, `PGP PRIVATE KEY BLOCK`.
                let near = bytes.len().min(from + MAX_LABEL + 5);
                count(near - from);
                let label = bytes[from..near]
                    .windows(5)
                    .position(|five| five == b"-----")
                    .map(|length| from + length)?;
                let says = text.get(from..label)?;
                if !says.contains("PRIVATE KEY") || says.contains('\n') {
                    return None;
                }
                let end = find(text, label + 5, "-----END ")
                    .and_then(|last| find(text, last + 9, "-----"))
                    .map_or(text.len(), |last| last + 5);
                Some((at, end))
            }
            Self::UrlPassword => {
                let scheme = run_within(bytes, at, MAX_SCHEME + 1, |byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-')
                });
                if scheme == at || scheme - at > MAX_SCHEME || !text[scheme..].starts_with("://") {
                    return None;
                }
                let user = scheme + 3;
                // Up to the last `@` before the address ends, or its path or
                // query begins: a password may hold one.
                let end = run(bytes, user, |byte| {
                    !ends_field(byte) && !matches!(byte, b'/' | b'?' | b'#')
                });
                let host = user + text[user..end].rfind('@')?;
                let password = user + text[user..host].find(':')? + 1;
                (password < host).then_some((password, host))
            }
            Self::Assigned => {
                let Given {
                    value,
                    quote,
                    prose,
                } = given(text, at)?;
                // Behind a name in prose most words are no secret. A long one is
                // told by its beginning, so that a run of names is not read to
                // its end from each of them. That it has nothing but capitals
                // is known only of one that was seen whole.
                if prose && quote.is_none() {
                    let word = |byte: u8| !byte.is_ascii_whitespace();
                    let seen = &bytes[value..run_within(bytes, value, MAX_LOOK + 1, word)];
                    let whole = seen.len() <= MAX_LOOK;
                    if !(is_mixed(seen) || whole && looks_made(seen)) {
                        return None;
                    }
                }
                let (end, closed) = value_end(bytes, value, quote);
                let said = &bytes[value..end];
                let no_secret = said.len() < MIN_VALUE || said.iter().all(u8::is_ascii_digit);
                (!no_secret).then(|| (value, reaches(text, value, end, closed)))
            }
            Self::Link { scheme } => {
                if !rest.starts_with(scheme) {
                    return None;
                }
                let body = at + scheme.len();
                let end = run(bytes, body, |byte| !ends_field(byte));
                (end > body).then_some((at, end))
            }
        }
    }
}

/// Whether a name says it holds a secret: with its case and its `_`, `-`
/// and `.` taken away, it ends with one of [`SECRET_NAMES`].
fn names_a_secret(name: &str) -> bool {
    let plain: String = name
        .chars()
        .filter(|character| !matches!(character, '_' | '-' | '.'))
        .map(|character| character.to_ascii_lowercase())
        .collect();
    SECRET_NAMES.iter().any(|secret| plain.ends_with(secret))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    thread_local! {
        /// The bytes read by every run since it was last set to nothing.
        pub(super) static READ: Cell<usize> = const { Cell::new(0) };
    }

    #[test]
    fn a_field_serialized_redacted_never_carries_the_secret() {
        #[derive(serde::Serialize)]
        struct Diagnostic {
            #[serde(serialize_with = "serialize_redacted")]
            message: String,
        }
        let json = serde_json::to_string(&Diagnostic {
            message: "qwen --version exited: proxy http://alice:hunter2@proxy.test:3128 refused"
                .to_string(),
        })
        .unwrap();
        assert!(!json.contains("hunter2"), "{json}");
        assert!(json.contains(REDACTED), "{json}");
        assert!(json.contains("qwen --version exited"), "{json}");
    }

    #[test]
    fn find_spans_covers_complete_secrets_without_splitting_on_named_markers() {
        let text = "postgres://admin:mySecretPass[redacted:host]@db.example.com and password=\"[redacted:email]RealPass1234\"";
        let spans = find_spans(text);
        let values: Vec<&str> = spans.iter().map(|&(s, e)| &text[s..e]).collect();
        assert_eq!(
            values,
            vec![
                "mySecretPass[redacted:host]",
                "[redacted:email]RealPass1234"
            ]
        );
    }

    /// A command a card shows is refused only for a key of a known form:
    /// one that names a variable, or holds a long random word, runs.
    #[test]
    fn a_known_key_is_found_and_a_variable_or_a_hash_is_none() {
        let keys = [
            "./deploy --token ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "curl -H 'Authorization: Bearer abcdefghijklmnop0123456789' x",
            "git clone https://me:hunter2hunter2@example.com/site.git",
            "AWS_ACCESS_KEY_ID=AKIAABCDEFGHIJKLMNOP ./sync",
        ];
        for command in keys {
            assert!(holds_known_key(command), "{command}");
        }
        let none = [
            "./deploy --token \"$TOKEN\"",
            "curl -H \"Authorization: Bearer $TOKEN\" x",
            "git clone https://me:$PASSWORD@example.com/site.git",
            "git checkout 3f2a9c1b7e4d5a6f8091a2b3c4d5e6f708192a3b",
            "PASSWORD=$DEPLOY_KEY ./run",
        ];
        for command in none {
            assert!(!holds_known_key(command), "{command}");
        }
    }

    #[test]
    fn redacting_again_changes_nothing_whatever_stands_next_to_what() {
        // Pieces of what the table looks for, and of what stands around
        // them, put next to each other in every order.
        let pieces = [
            "sk-a1B2c3D4e5F6g7H8i9J0k1L2",
            "ghp_x1Y2x3Y4x5Y6x7Y8x9Y0x1Y2",
            "AKIAIOSFODNN7EXAMPLE",
            "eyJhbGciOiJub25lIn0.eyJzdWIiOiJ0ZXN0In0.c2lnbmF0dXJl",
            "Bearer a1b2c3d4e5f6g7h8",
            "bearer",
            "Authorization: Token ",
            "Proxy-Authorization: 9f8e7d6c5b4a3928",
            "-----BEGIN PRIVATE KEY-----",
            "\nMIIB\n",
            "-----END PRIVATE KEY-----",
            "https://",
            "postgres://admin:hunter2@db",
            "user:pw@host",
            "token=",
            "password: ",
            "\"secret\": \"",
            "secret := `",
            "{\"token\": {",
            "abcdefgh1234",
            "dure-team:1:abc",
            "dure-team:",
            REDACTED,
            "x",
            "\"",
            "\\n",
            "@",
            ":",
            "=",
            "-",
            " ",
        ];
        let mut texts = Vec::new();
        for one in pieces {
            for other in pieces {
                texts.push(format!("{one}{other}"));
                for third in pieces {
                    texts.push(format!("{one}{other}{third}"));
                }
            }
        }
        for text in texts {
            let once = redact(&text);
            let again = redact(&once.text);
            assert_eq!(again.text, once.text, "{text:?}");
            assert!(again.found.is_empty(), "{text:?}: {:?}", again.found);
        }
    }

    #[test]
    fn a_reading_takes_what_stands_beside_what_was_taken_out_before() {
        // One reading, with something already taken out after a secret:
        // the secret goes all the same.
        for (text, kept) in [
            (
                "Server=db;Password=hunter2hunter2;ApiKey=[redacted]",
                "Server=db;Password=[redacted][redacted]",
            ),
            (
                "-----BEGIN PRIVATE KEY-----\nMIIB\nabcd and later token=[redacted]",
                "[redacted][redacted]",
            ),
            (
                "sk-a1B2c3D4e5F6g7H8i9J0k1L2[redacted]",
                "[redacted][redacted]",
            ),
        ] {
            assert_eq!(read_through(text).text, kept, "{text:?}");
        }
        // What one reading leaves reading as a secret, the next takes.
        let text = "bearer SECRETACCESSKEY=abcdefghijkl";
        let first = read_through(text);
        assert_eq!(first.text, "bearer SECRETACCESSKEY=[redacted]");
        assert!(!read_through(&first.text).found.is_empty());
        let whole = redact(text);
        assert_eq!(whole.text, "bearer [redacted][redacted]");
        assert!(redact(&whole.text).found.is_empty());
    }

    #[test]
    fn a_text_is_read_through_a_few_times_however_it_is_made() {
        // Texts made to be read again from every place in them: a word
        // begins at every other byte, and each could be the start of a
        // name, a scheme or a token that never ends.
        let texts = [
            "a-".repeat(8 * 1024),
            "a.".repeat(8 * 1024),
            "token=[redacted].".repeat(1024),
            "\"token\": \"[redacted]".repeat(1024),
            "x://".repeat(4 * 1024),
            "x://a.".repeat(3 * 1024),
            "sk-".repeat(5 * 1024),
            "eyJ.".repeat(4 * 1024),
            "eyJx-".repeat(3 * 1024),
            "eyJxxxx.eyJxxxx-".repeat(1024),
            "bearer ".repeat(2 * 1024),
            "bearer-".repeat(2 * 1024),
            "bearer a-".repeat(2 * 1024),
            "ghp_a-".repeat(3 * 1024),
            "a.token ".repeat(2 * 1024),
            format!("{}token=", "a.".repeat(30)).repeat(256),
            format!("{}:x@h ", "a://ghp_aaaaaaaaaaaaaaaaaaaaaaa1").repeat(256),
            "password=12345678901234567890 ".repeat(512),
            "token*=".repeat(2 * 1024),
            "**token:**".repeat(1638),
            "-----BEGIN ".repeat(1024),
            "-----BEGIN PRIVATE KEY----".repeat(512),
            format!("-----BEGIN {}", "x".repeat(16 * 1024)),
            // Values within values, in every way of enclosing them.
            "token=".repeat(2 * 1024),
            "token=\"".repeat(2 * 1024),
            "token='token=\"".repeat(1024),
            "token=\\\"token=`".repeat(1024),
            "{\"token\": ".repeat(1024),
            "{\"token\":\"\\".repeat(1024),
            "token=x@y://a:b@".repeat(1024),
            "a://b:c@@@@".repeat(1024),
            // Nothing is read to where something already stands for a
            // secret from each place before it.
            format!("{}{REDACTED}", "token=".repeat(2 * 1024)),
            format!("{}{REDACTED}", "dure-team:".repeat(1024)),
            format!("{}{REDACTED}", "-----BEGIN PRIVATE KEY----- ".repeat(512)),
        ];
        for text in texts {
            READ.with(|read| read.set(0));
            let once = redact(&text);
            let read = READ.with(Cell::get);
            // From each place a word begins, a name, a scheme and a label
            // are read at most as far as the longest that is looked for, and
            // so is the beginning of a bare value in prose. What is given to
            // a name and taken out is read once to find its end and once to
            // look through it. So there are so many bytes for each byte of
            // the text in one reading, whatever its length, and a text is
            // read only so many times. Read again from every place, this
            // text would cost thousands of times its length.
            let most_from_a_place = 2 * (MAX_NAME + MAX_SCHEME + 8);
            assert!(
                read <= MAX_PASSES * most_from_a_place * text.len(),
                "{} bytes read for {} of {:?}...",
                read,
                text.len(),
                &text[..12]
            );
            let reading = read_through(&text);
            assert_eq!(reading.found.is_empty(), once.found.is_empty());
            assert_eq!(redact(&once.text).text, once.text);
        }
    }

    #[test]
    fn a_name_says_it_holds_a_secret_by_how_it_ends() {
        for name in [
            "password",
            "DB_PASSWORD",
            "GITHUB_TOKEN",
            "client-secret",
            "apiKey",
            "API_KEY",
            "aws.secret.access.key",
            "private_key",
            "STRIPE_SECRET_KEY",
        ] {
            assert!(names_a_secret(name), "{name}");
        }
        for name in [
            "max_tokens",
            "token_count",
            "tokenizer",
            "password_hint",
            "secretary_name",
            "key",
            "keyboard",
        ] {
            assert!(!names_a_secret(name), "{name}");
        }
    }

    #[test]
    fn every_kind_in_the_table_is_a_name_a_document_can_carry() {
        for pattern in PATTERNS {
            assert!(
                pattern
                    .kind
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_'),
                "{}",
                pattern.kind
            );
        }
        // What stands for a secret is itself never taken for one.
        assert_eq!(redact(REDACTED).text, REDACTED);
        assert!(redact(REDACTED).found.is_empty());
    }

    #[test]
    fn find_spans_covers_key_block_with_embedded_redacted_marker() {
        let key = concat!(
            "before\n",
            "-----BEGIN PGP PRIVATE KEY BLOCK-----\n",
            "Comment: [redacted]\n",
            "\n",
            "lQOYBGSecretBodyLineOne\n",
            "lQOYBGSecretBodyLineTwo\n",
            "-----END PGP PRIVATE KEY BLOCK-----\n",
            "after\n",
        );
        let spans = find_spans(key);
        assert_eq!(spans.len(), 1, "{spans:?}");
        let covered = &key[spans[0].0..spans[0].1];
        assert!(covered.starts_with("-----BEGIN PGP PRIVATE KEY BLOCK-----"));
        assert!(covered.contains("lQOYBGSecretBodyLineOne"));
        assert!(covered.ends_with("-----END PGP PRIVATE KEY BLOCK-----"));

        // Value prefix immediately before a key block stays in the same scan
        // so `token=abc123-----BEGIN...` covers `abc123` too.
        let prefixed = concat!(
            "token=abc123-----BEGIN PGP PRIVATE KEY BLOCK-----\n",
            "Comment: [redacted]\n",
            "lQOYBGSecretBody\n",
            "-----END PGP PRIVATE KEY BLOCK-----\n",
        );
        let prefixed_spans = find_spans(prefixed);
        assert_eq!(prefixed_spans.len(), 1, "{prefixed_spans:?}");
        let covered_prefixed = &prefixed[prefixed_spans[0].0..prefixed_spans[0].1];
        assert!(
            covered_prefixed.starts_with("abc123-----BEGIN PGP PRIVATE KEY BLOCK-----"),
            "{covered_prefixed:?}"
        );
        assert!(covered_prefixed.contains("lQOYBGSecretBody"));
        assert!(covered_prefixed.ends_with("-----END PGP PRIVATE KEY BLOCK-----"));
    }
}
