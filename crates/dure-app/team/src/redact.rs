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
    /// A private key block, from its first line to its last, or to the end
    /// of the text when it is cut off. All of it goes.
    KeyBlock,
    /// An address with a name and a password before its host. The password
    /// goes.
    UrlPassword,
    /// A name that says it holds a secret, `=` or `:`, and a value. The
    /// value goes.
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
];

/// The shortest value of a secret name that is taken out, and the shortest
/// credential after `Bearer`.
const MIN_VALUE: usize = 8;
const MIN_BEARER: usize = 12;
/// The shortest run of each part of a signed token.
const MIN_SIGNED_PART: usize = 4;
/// The longest name looked at, and the longest scheme of an address.
const MAX_NAME: usize = 64;
const MAX_SCHEME: usize = 16;

/// Takes out of `text` everything the table recognizes. Doing it again
/// changes nothing more.
pub fn redact(text: &str) -> Redacted {
    let bytes = text.as_bytes();
    let mut out = "".to_string();
    out.reserve(text.len());
    let mut found: Vec<&'static str> = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        // A secret begins where a word begins: `task-force` holds no key.
        let begins = at == 0 || !is_word(bytes[at - 1]);
        let hit = begins
            .then(|| {
                PATTERNS
                    .iter()
                    .find_map(|pattern| Some((pattern.kind, pattern.find.at(text, at)?)))
            })
            .flatten();
        match hit {
            Some((kind, (from, to))) => {
                out.push_str(&text[at..from]);
                out.push_str(REDACTED);
                if !found.contains(&kind) {
                    found.push(kind);
                }
                at = to;
            }
            None => {
                let next = text[at..]
                    .chars()
                    .next()
                    .map_or(1, |character| character.len_utf8());
                out.push_str(&text[at..at + next]);
                at += next;
            }
        }
    }
    Redacted { text: out, found }
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_token(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

/// Where the run of bytes `allowed` lets through ends, from `from`.
fn run(bytes: &[u8], from: usize, allowed: impl Fn(u8) -> bool) -> usize {
    let length = bytes[from..]
        .iter()
        .take_while(|byte| allowed(**byte))
        .count();
    from + length
}

impl Find {
    /// The bytes to take out, when this kind of secret begins at `at`.
    /// Whatever of it lies before them is kept.
    fn at(&self, text: &str, at: usize) -> Option<(usize, usize)> {
        let bytes = text.as_bytes();
        let rest = &text[at..];
        match self {
            Self::Prefixed { prefix, min } => {
                let body = at + prefix.len();
                let end = run(bytes, body.min(bytes.len()), is_token);
                (rest.starts_with(prefix) && end - body >= *min).then_some((at, end))
            }
            Self::SignedToken => {
                if !rest.starts_with("eyJ") {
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
                let start = run(bytes, after, |byte| matches!(byte, b' ' | b'\t'));
                let end = run(bytes, start, |byte| {
                    is_token(byte) || matches!(byte, b'.' | b'~' | b'+' | b'/' | b'=')
                });
                (start > after && end - start >= MIN_BEARER).then_some((start, end))
            }
            Self::KeyBlock => {
                let label = rest.strip_prefix("-----BEGIN ")?;
                let (label, body) = label.split_once("-----")?;
                if !label.ends_with("PRIVATE KEY") || label.contains('\n') {
                    return None;
                }
                let end = body
                    .split_once("-----END ")
                    .and_then(|(_, last)| last.split_once("-----"))
                    .map_or(text.len(), |(_, after)| text.len() - after.len());
                Some((at, end))
            }
            Self::UrlPassword => {
                let scheme = run(bytes, at, |byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-')
                });
                if scheme == at || scheme - at > MAX_SCHEME || !text[scheme..].starts_with("://") {
                    return None;
                }
                let user = scheme + 3;
                // Up to the host: whatever comes before the first `@`,
                // unless a path, a query or a space comes first.
                let host = run(bytes, user, |byte| {
                    !byte.is_ascii_whitespace() && !matches!(byte, b'@' | b'/' | b'?' | b'#')
                });
                if bytes.get(host) != Some(&b'@') {
                    return None;
                }
                let colon = text[user..host].find(':')?;
                let password = user + colon + 1;
                (password < host && &text[password..host] != REDACTED).then_some((password, host))
            }
            Self::Assigned => {
                let name = run(bytes, at, |byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')
                });
                if name == at || name - at > MAX_NAME || !names_a_secret(&text[at..name]) {
                    return None;
                }
                let blank = |byte| matches!(byte, b' ' | b'\t');
                let quote = |byte| matches!(byte, b'"' | b'\'');
                // `"password": "…"` closes its name's quote before the colon.
                let mut next = name;
                if bytes.get(next).copied().is_some_and(quote) {
                    next += 1;
                }
                next = run(bytes, next, blank);
                if !matches!(bytes.get(next), Some(b'=' | b':')) {
                    return None;
                }
                next = run(bytes, next + 1, blank);
                // A quoted value runs to its closing quote on the same
                // line; a bare one to the next space.
                let end = match bytes.get(next).copied().filter(|byte| quote(*byte)) {
                    Some(opening) => {
                        next += 1;
                        run(bytes, next, |byte| byte != opening && byte != b'\n')
                    }
                    None => run(bytes, next, |byte| !byte.is_ascii_whitespace()),
                };
                let value = &text[next..end];
                let only_digits = value.bytes().all(|byte| byte.is_ascii_digit());
                (value.len() >= MIN_VALUE && !only_digits && !value.starts_with(REDACTED))
                    .then_some((next, end))
            }
            Self::Link { scheme } => {
                let body = at + scheme.len();
                let end = run(bytes, body.min(bytes.len()), |byte| {
                    !byte.is_ascii_whitespace()
                });
                (rest.starts_with(scheme) && end > body).then_some((at, end))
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
    use super::*;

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
}
