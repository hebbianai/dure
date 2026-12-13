//! Which program signs a provider in, and how its output reads: the page the
//! person opens, the code they enter there, and whether the provider then
//! waits for the code its page shows. The wording matched here is what each
//! provider printed without a terminal or a browser (Codex CLI 0.177, Claude
//! Code 2.1.346), so a provider that changes it shows up in these tests.

/// One provider's own sign-in, as a row of data.
pub(super) struct SignInProgram {
    pub(super) provider: &'static str,
    /// Found on the backend's PATH, as a launch finds the provider.
    pub(super) executable: &'static str,
    pub(super) arguments: &'static [&'static str],
    /// The provider prints a one-time code for the person to enter on its page.
    pub(super) shows_code: bool,
    /// The provider waits for the code its page shows after sign-in, read
    /// from its input after this prompt.
    pub(super) code_prompt: Option<&'static str>,
}

const PROGRAMS: &[SignInProgram] = &[
    // Device-code sign-in: Codex polls until the person enters the code.
    SignInProgram {
        provider: "codex",
        executable: "codex",
        arguments: &["login", "--device-auth"],
        shows_code: true,
        code_prompt: None,
    },
    // On a host without a browser, Claude Code prints its page and reads the
    // code that page shows after sign-in.
    SignInProgram {
        provider: "claude",
        executable: "claude",
        arguments: &["auth", "login"],
        shows_code: false,
        code_prompt: Some("Paste code here if prompted >"),
    },
];

/// The sign-in program of a provider this backend can sign in.
pub(super) fn sign_in_program(provider: &str) -> Option<&'static SignInProgram> {
    PROGRAMS.iter().find(|program| program.provider == provider)
}

/// What the provider has asked of the person so far.
#[derive(Debug, Default, Eq, PartialEq)]
pub(super) struct SignInPrompt {
    pub(super) url: Option<String>,
    pub(super) code: Option<String>,
    /// The provider waits for the code its page shows.
    pub(super) asks_for_code: bool,
    /// The provider's last line after the person's latest answer, such as
    /// why it did not take the code.
    pub(super) notice: Option<String>,
}

const MAX_URL_BYTES: usize = 2048;
const MAX_PUBLIC_LINE_CHARS: usize = 300;

impl SignInProgram {
    /// Reads the provider's output so far. `answered_at` is the length of
    /// that output when the person last answered.
    pub(super) fn read(&self, output: &str, answered_at: Option<usize>) -> SignInPrompt {
        let Some((url, after_url)) = first_url(output) else {
            return SignInPrompt::default();
        };
        let notice = answered_at
            .and_then(|offset| output.get(offset..))
            .and_then(|answered| self.last_line(answered));
        SignInPrompt {
            url: Some(url.to_owned()),
            code: self
                .shows_code
                .then(|| complete_words(&output[after_url..]).find(|word| one_time_code(word)))
                .flatten()
                .map(str::to_owned),
            asks_for_code: self.code_prompt.is_some(),
            notice,
        }
    }

    /// The provider's last line of `output` that a client may show: one short
    /// line without a path, its own prompt left out.
    pub(super) fn last_line(&self, output: &str) -> Option<String> {
        let output = match self.code_prompt {
            Some(prompt) => output.replace(prompt, "\n"),
            None => output.to_owned(),
        };
        let line = output
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())?;
        (line.chars().count() <= MAX_PUBLIC_LINE_CHARS
            && !line
                .chars()
                .any(|character| character.is_control() || matches!(character, '/' | '\\' | '~')))
        .then(|| line.to_owned())
    }
}

/// The first `https://` address and where the output continues after it.
/// An address the provider has not finished printing is not one yet.
fn first_url(output: &str) -> Option<(&str, usize)> {
    let start = output.find("https://")?;
    let url = complete_words(&output[start..]).next()?;
    (url.len() <= MAX_URL_BYTES && url.bytes().all(|byte| byte.is_ascii_graphic()))
        .then_some((url, start + url.len()))
}

/// The words of `text` that whitespace already ends: the last one may still
/// be printing.
fn complete_words(text: &str) -> std::str::SplitWhitespace<'_> {
    let end = text.rfind(char::is_whitespace).unwrap_or(0);
    text[..end].split_whitespace()
}

/// A one-time code as providers print it: groups of capitals and digits
/// joined by `-`, such as `ZML1-2ZVMR`.
fn one_time_code(word: &str) -> bool {
    let groups: Vec<&str> = word.split('-').collect();
    word.len() <= 32
        && groups.len() >= 2
        && groups.iter().all(|group| {
            (3..=8).contains(&group.len())
                && group
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        })
}

/// A terminal's output as plain text: escape sequences dropped, and each
/// carriage return a line break. An escape sequence cut off at the end is
/// dropped too, so the text of a prefix is a prefix of the text.
pub(super) fn plain_text(bytes: &[u8]) -> String {
    let mut plain = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            0x1b => index = escape_end(bytes, index),
            b'\r' => {
                if bytes.get(index + 1) != Some(&b'\n') {
                    plain.push(b'\n');
                }
                index += 1;
            }
            byte => {
                plain.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&plain).into_owned()
}

/// Where the escape sequence that starts at `start` ends.
fn escape_end(bytes: &[u8], start: usize) -> usize {
    match bytes.get(start + 1) {
        // CSI: parameters, then one final byte.
        Some(b'[') => bytes[start + 2..]
            .iter()
            .position(|byte| (0x40..=0x7e).contains(byte))
            .map_or(bytes.len(), |end| start + 2 + end + 1),
        // OSC: up to BEL or ST.
        Some(b']') => {
            let rest = &bytes[start + 2..];
            rest.iter()
                .enumerate()
                .find_map(|(offset, byte)| match byte {
                    0x07 => Some(start + 2 + offset + 1),
                    0x1b if rest.get(offset + 1) == Some(&b'\\') => Some(start + 2 + offset + 2),
                    _ => None,
                })
                .unwrap_or(bytes.len())
        }
        Some(_) => start + 2,
        None => bytes.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // What `codex login --device-auth` printed without a terminal.
    const CODEX: &[u8] = b"\nWelcome to Codex [v\x1b[90m0.177.4\x1b[0m]\n\x1b[90mOpenAI's command-line coding agent\x1b[0m\n\nFollow these steps to sign in with ChatGPT using device code authorization:\n\n1. Open this link in your browser and sign in to your account\n   \x1b[94mhttps://auth.openai.com/codex/device\x1b[0m\n\n2. Enter this one-time code \x1b[90m(expires in 15 minutes)\x1b[0m\n   \x1b[94mZML1-2ZVMR\x1b[0m\n\n\x1b[90mContinue only if you started this login in Codex. If a website or another person gave you this code, cancel.\x1b[0m\n";

    // What `claude auth login` printed on a host without a browser or terminal.
    const CLAUDE: &str = "Opening browser to sign in\u{2026}\nIf the browser didn't open, visit:\nhttps://claude.ai/oauth/authorize?z-M0nIjpqQ0e5HpMg02EYNVGxX44ES8RwkgExQS7KZlW0\nPaste code here if prompted > ";

    fn program(provider: &str) -> &'static SignInProgram {
        sign_in_program(provider).unwrap()
    }

    #[test]
    fn codex_shows_its_page_and_one_time_code() {
        let output = plain_text(CODEX);
        assert_eq!(
            program("codex").read(&output, None),
            SignInPrompt {
                url: Some("https://auth.openai.com/codex/device".into()),
                code: Some("ZML1-2ZVMR".into()),
                asks_for_code: false,
                notice: None,
            }
        );
    }

    #[test]
    fn claude_shows_its_page_and_waits_for_the_code_it_shows() {
        let prompt = program("claude").read(CLAUDE, None);
        assert_eq!(
            prompt.url.as_deref(),
            Some("https://claude.ai/oauth/authorize?z-M0nIjpqQ0e5HpMg02EYNVGxX44ES8RwkgExQS7KZlW0")
        );
        assert_eq!(prompt.code, None);
        assert!(prompt.asks_for_code);
    }

    #[test]
    fn nothing_is_asked_before_the_page_is_printed() {
        assert_eq!(
            program("claude").read("Opening browser to sign in\u{2026}\n", None),
            SignInPrompt::default()
        );
        // An address or a code the provider is still printing is not shown.
        let codex = program("codex");
        assert_eq!(
            codex.read("1. Open\n   https://auth.openai.com/co", None),
            SignInPrompt::default()
        );
        let cut = codex.read("https://auth.openai.com/codex/device\n   ZML1-2Z", None);
        assert_eq!(
            cut.url.as_deref(),
            Some("https://auth.openai.com/codex/device")
        );
        assert_eq!(cut.code, None);
    }

    #[test]
    fn the_provider_s_word_on_an_answer_is_its_last_line_after_it() {
        let claude = program("claude");
        let answered = format!(
            "{CLAUDE}That doesn't look like the full code. Copy all of it, including the # in the middle.\nPaste code here if prompted > "
        );
        assert_eq!(
            claude.read(&answered, Some(CLAUDE.len())).notice.as_deref(),
            Some(
                "That doesn't look like the full code. Copy all of it, including the # in the middle."
            )
        );
        // Before any answer, the provider has said nothing about one.
        assert_eq!(claude.read(&answered, None).notice, None);
        // Only the prompt after the answer: nothing to show.
        assert_eq!(
            claude
                .read(
                    &format!("{CLAUDE}\nPaste code here if prompted > "),
                    Some(CLAUDE.len())
                )
                .notice,
            None
        );
    }

    #[test]
    fn a_line_with_a_path_or_a_control_character_is_not_shown() {
        let claude = program("claude");
        assert_eq!(
            claude.last_line(
                "Couldn't log in: That code wasn't accepted. Sign in again to get a new code.\n"
            ),
            Some(
                "Couldn't log in: That code wasn't accepted. Sign in again to get a new code."
                    .into()
            )
        );
        assert_eq!(
            claude.last_line("could not write /home/person/.claude/x\n"),
            None
        );
        assert_eq!(claude.last_line("C:\\Users\\person\n"), None);
        assert_eq!(claude.last_line("see ~/.claude\n"), None);
        assert_eq!(claude.last_line(&"x".repeat(301)), None);
        assert_eq!(claude.last_line("\n  \n"), None);
    }

    #[test]
    fn one_time_codes_are_groups_of_capitals_and_digits() {
        for code in ["ZML1-2ZVMR", "ABCD-EFGH", "AB12-CD34-EF56"] {
            assert!(one_time_code(code), "{code}");
        }
        for word in [
            "ZML1",
            "zml1-2zvmr",
            "AB-CD",
            "ABCD-",
            "-ABCD",
            "ABCD_EFGH",
            "(expires",
        ] {
            assert!(!one_time_code(word), "{word}");
        }
    }

    #[test]
    fn escape_sequences_and_carriage_returns_leave_plain_lines() {
        assert_eq!(plain_text(b"a\x1b[94mb\x1b[0m\r\nc\rd"), "ab\nc\nd");
        assert_eq!(
            plain_text(b"a\x1b]8;;https://x\x07link\x1b]8;;\x1b\\z"),
            "alinkz"
        );
        assert_eq!(plain_text(b"cut\x1b[9"), "cut");
        assert_eq!(plain_text(b"\x1b"), "");
    }

    #[test]
    fn a_long_or_unprintable_address_is_not_a_page() {
        let long = format!("https://x/{}\n", "a".repeat(MAX_URL_BYTES));
        assert_eq!(program("codex").read(&long, None), SignInPrompt::default());
    }

    #[test]
    fn only_providers_with_a_sign_in_program_are_signed_in() {
        assert!(sign_in_program("codex").is_some());
        assert!(sign_in_program("claude").is_some());
        assert!(sign_in_program("kimi").is_none());
    }
}
