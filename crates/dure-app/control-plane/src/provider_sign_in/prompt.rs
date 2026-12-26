//! Which program signs a provider in, and how its output reads: the page the
//! person opens, the code they enter there, and whether the provider then
//! waits for the code its page shows. The wording matched here is what each
//! provider printed without a terminal or a browser (Codex CLI 0.177, Claude
//! Code 2.1.346, agy 1.5.30), so a provider that changes it shows up in these
//! tests.

use hmux_session_protocol::is_program_status_format_char;

/// One provider's own sign-in, as a row of data.
pub(super) struct SignInProgram {
    pub(super) provider: &'static str,
    /// Found on the backend's PATH, as a launch finds the provider.
    pub(super) executable: &'static str,
    pub(super) arguments: &'static [&'static str],
    /// The hosts of the provider's own sign-in pages. Only an `https` page
    /// on one of them is shown, so a link the provider prints beside it, or
    /// a program that only takes its name, never becomes the page to open.
    pub(super) sign_in_hosts: &'static [&'static str],
    /// The provider prints a one-time code for the person to enter on its page.
    pub(super) shows_code: bool,
    /// The provider waits for the code its page shows after sign-in, read
    /// from its input after one of these prompts.
    pub(super) code_prompts: &'static [&'static str],
}

const PROGRAMS: &[SignInProgram] = &[
    // Device-code sign-in: Codex polls until the person enters the code.
    SignInProgram {
        provider: "codex",
        executable: "codex",
        arguments: &["login", "--device-auth"],
        sign_in_hosts: &["auth.openai.com"],
        shows_code: true,
        code_prompts: &[],
    },
    // On a host without a browser, Claude Code prints its page and reads the
    // code that page shows. Its pages are on claude.ai and claude.com for a
    // Claude account and on platform.claude.com for the Console, and it asks
    // for the code with either prompt.
    SignInProgram {
        provider: "claude",
        executable: "claude",
        arguments: &["auth", "login"],
        sign_in_hosts: &["claude.ai", "claude.com", "platform.claude.com"],
        shows_code: false,
        code_prompts: &["Paste code here if prompted >", "Paste code here >"],
    },
    // agy (1.5.30) without a browser prints Google's page, whose callback
    // page shows the code it then reads. It runs on the account's own folder
    // (`dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1`), never the person's
    // keychain login.
    SignInProgram {
        provider: "antigravity",
        executable: "agy",
        arguments: dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1.sign_in_arguments(),
        sign_in_hosts: &["accounts.google.com"],
        shows_code: false,
        code_prompts: &["Paste the authorization code (or full callback URL) and press Enter:"],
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
        let mut words = complete_words(output);
        let Some(url) = words.by_ref().find(|word| self.sign_in_page(word)) else {
            return SignInPrompt::default();
        };
        let notice = answered_at
            .and_then(|offset| output.get(offset..))
            .and_then(|answered| self.last_line(answered));
        SignInPrompt {
            url: Some(url.to_owned()),
            // The code is the one printed after the page.
            code: self
                .shows_code
                .then(|| words.find(|word| one_time_code(word)))
                .flatten()
                .map(str::to_owned),
            asks_for_code: !self.code_prompts.is_empty(),
            notice,
        }
    }

    /// Whether `word` is one of the provider's own sign-in pages: `https`, a
    /// host of its own as it is, with neither a user nor a port before the
    /// path.
    fn sign_in_page(&self, word: &str) -> bool {
        let Some(rest) = word.strip_prefix("https://") else {
            return false;
        };
        let host = rest.find(['/', '?', '#']).map_or(rest, |end| &rest[..end]);
        word.len() <= MAX_URL_BYTES
            && word.bytes().all(|byte| byte.is_ascii_graphic())
            && self.sign_in_hosts.contains(&host)
    }

    /// The provider's last line of `output` that a client may show, its own
    /// prompts left out.
    pub(super) fn last_line(&self, output: &str) -> Option<String> {
        let output = self
            .code_prompts
            .iter()
            .fold(output.to_owned(), |output, prompt| {
                output.replace(prompt, "\n")
            });
        let line = output
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())?;
        // Even a short printable diagnostic could include a credential.
        // Only forward known replies to a code, never arbitrary output.
        match (self.provider, line) {
            (
                "claude",
                "That doesn't look like the full code. Copy all of it, including the # in the middle."
                | "That code wasn't accepted."
                | "Couldn't log in: That code wasn't accepted."
                | "Couldn't log in: That code wasn't accepted. Sign in again to get a new code.",
            )
            | (
                "antigravity",
                "Error: login cancelled: no authorization code was entered"
                | "Error: exchange failed",
            ) => public_line(line),
            _ => None,
        }
    }
}

/// `line` as a client may show it: one short line of printable characters
/// without a path. Control and format characters (bidirectional controls,
/// zero-width characters), line and paragraph separators, private-use
/// characters and any whitespace but a space are refused.
pub(super) fn public_line(line: &str) -> Option<String> {
    let line = line.trim();
    (!line.is_empty()
        && line.chars().count() <= MAX_PUBLIC_LINE_CHARS
        && line.chars().all(public_character))
    .then(|| line.to_owned())
}

fn public_character(character: char) -> bool {
    character == ' '
        || !(character.is_whitespace()
            || character.is_control()
            || is_program_status_format_char(character)
            || matches!(
                u32::from(character),
                0xE000..=0xF8FF | 0xF_0000..=0xF_FFFD | 0x10_0000..=0x10_FFFD
            )
            || matches!(character, '/' | '\\' | '~'))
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

    // What `agy login --no-browser` (1.5.30) printed without a terminal; its
    // state and challenge are shortened.
    const ANTIGRAVITY: &str = "Open this URL in a browser to sign in with Google:\n\n  https://accounts.google.com/o/oauth2/auth?access_type=offline&client_id=884354919052-36trc1jjb3tguiac32ov6cod268c5blh.apps.googleusercontent.com&code_challenge=Zm9v&code_challenge_method=S256&prompt=consent&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&response_type=code&scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fflexible-api&state=YmFy\n\nPaste the authorization code (or full callback URL) and press Enter:\n";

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
    fn antigravity_shows_google_s_page_and_waits_for_the_code_its_callback_shows() {
        let antigravity = program("antigravity");
        assert_eq!(antigravity.arguments, ["login", "--no-browser"]);
        let prompt = antigravity.read(ANTIGRAVITY, None);
        assert!(
            prompt
                .url
                .as_deref()
                .is_some_and(|url| url.starts_with("https://accounts.google.com/o/oauth2/auth?"))
        );
        assert_eq!(prompt.code, None);
        assert!(prompt.asks_for_code);
        assert_eq!(antigravity.last_line(ANTIGRAVITY), None);
        assert_eq!(
            antigravity
                .last_line("Error: login cancelled: no authorization code was entered\n")
                .as_deref(),
            Some("Error: login cancelled: no authorization code was entered")
        );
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
    fn raw_diagnostics_are_never_notices_or_failure_messages() {
        let diagnostic = "private-fixture-value";
        for provider in PROGRAMS {
            assert!(provider.last_line(diagnostic).is_none());
        }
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
        let long = format!("https://auth.openai.com/{}\n", "a".repeat(MAX_URL_BYTES));
        assert_eq!(program("codex").read(&long, None), SignInPrompt::default());
    }

    #[test]
    fn only_the_provider_s_own_sign_in_page_is_the_page() {
        let codex = program("codex");
        // A link printed before the page, and a code before it, are passed by.
        let decoyed = codex.read(
            "Help: https://docs.example.com/codex ABCD-EFGH\n1. Open https://auth.openai.com/codex/device\n   ZML1-2ZVMR\n",
            None,
        );
        assert_eq!(
            decoyed.url.as_deref(),
            Some("https://auth.openai.com/codex/device")
        );
        assert_eq!(decoyed.code.as_deref(), Some("ZML1-2ZVMR"));
        // A page that only looks like the provider's is never one.
        for word in [
            "https://auth.openai.com@evil.example/codex/device",
            "https://evil.example@auth.openai.com/codex/device",
            "https://auth.openai.com:8443/codex/device",
            "https://auth.openai.com.evil.example/codex/device",
            "https://AUTH.openai.com/codex/device",
            "https://auth.openai.com\\@evil.example/",
            "http://auth.openai.com/codex/device",
            "(https://auth.openai.com/codex/device)",
            "https://claude.ai/oauth/authorize",
        ] {
            assert_eq!(
                codex.read(&format!("{word}\n   ZML1-2ZVMR\n"), None),
                SignInPrompt::default(),
                "{word}"
            );
        }
        // Claude's pages for a Claude account and for the Console.
        let claude = program("claude");
        for page in [
            "https://claude.ai/oauth/authorize?x=1",
            "https://claude.com/cai/oauth/authorize?x=1",
            "https://platform.claude.com/oauth/authorize?x=1",
        ] {
            assert_eq!(
                claude.read(&format!("{page}\n"), None).url.as_deref(),
                Some(page)
            );
        }
        assert_eq!(
            claude.read("https://auth.openai.com/codex/device\n", None),
            SignInPrompt::default()
        );
    }

    #[test]
    fn every_claude_code_prompt_is_left_out_of_its_words() {
        let claude = program("claude");
        for prompt in ["Paste code here if prompted > ", "Paste code here > "] {
            assert_eq!(claude.last_line(&format!("\n{prompt}")), None, "{prompt}");
            assert_eq!(
                claude
                    .last_line(&format!("That code wasn't accepted.\n{prompt}"))
                    .as_deref(),
                Some("That code wasn't accepted."),
                "{prompt}"
            );
        }
    }

    #[test]
    fn a_public_line_holds_only_printable_characters() {
        assert_eq!(
            public_line("  Login successful \u{2026} \u{1F600}  ").as_deref(),
            Some("Login successful \u{2026} \u{1F600}")
        );
        for line in [
            "abc\u{202E}fed",
            "first\u{2028}second",
            "first\u{2029}second",
            "zero\u{200B}width",
            "isolate\u{2066}x",
            "private\u{E000}use",
            "no\u{00A0}break",
            "tab\there",
            "bell\u{7}",
            "see /etc/passwd",
        ] {
            assert_eq!(public_line(line), None, "{line:?}");
        }
        // A provider's word on an answer is refused the same way.
        assert_eq!(
            program("claude").last_line("Couldn't log in\u{202E}.\n"),
            None
        );
    }

    #[test]
    fn only_providers_with_a_sign_in_program_are_signed_in() {
        assert!(sign_in_program("codex").is_some());
        assert!(sign_in_program("claude").is_some());
        assert!(sign_in_program("antigravity").is_some());
        assert!(sign_in_program("kimi").is_none());
    }
}
