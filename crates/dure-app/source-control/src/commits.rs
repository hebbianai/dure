use serde::Serialize;

/// How many commits one read returns.
///
/// A phone screen cannot use more, and an unbounded list is a way to make one
/// request expensive.
pub const MAX_COMMITS: usize = 200;

/// One more than [`MAX_COMMITS`], so a cut list can be told from a whole one.
const MAX_COUNT: &str = "--max-count=201";

/// Four fields per record, split by the unit separator: a subject with a tab
/// or a pipe in it stays one field.
const FORMAT: &str = "--format=%h\x1f%s\x1f%an\x1f%ad";

/// One commit, in the shape the phone draws a row from.
///
/// Serialized in the desktop's IPC shape. The gateway maps it into the phone's
/// own document instead.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub short_sha: String,
    pub subject: String,
    pub author: String,
    /// Already human ("2 hours ago"), made by the reader with
    /// `--date=relative`, so the phone never reconciles two clocks to draw a
    /// row and one commit cannot read as two different times on two screens.
    pub when: String,
}

/// The commits one read returned, newest first.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CommitLog {
    pub commits: Vec<Commit>,
    /// The range held more than [`MAX_COMMITS`]; the oldest were left out.
    pub truncated: bool,
}

/// The `git log` argv that reads the commits in `range`, for [`parse_log`].
///
/// `--no-show-signature` is not cosmetic. `git log` honours
/// `log.showSignature`, and a box owner who turned it on for themselves would
/// have a mere read spawn `gpg.program` on whatever signature bytes a commit
/// object carries — bytes a remote phone just asked to have read. Measured on
/// git 2.55.0: with that setting on, a forged `gpgsig` header ran the
/// configured program; with this flag, it did not.
#[must_use]
pub fn log_arguments(range: &str) -> [&str; 7] {
    [
        "log",
        "--no-color",
        "--no-show-signature",
        "--date=relative",
        MAX_COUNT,
        FORMAT,
        range,
    ]
}

/// Parse what [`log_arguments`] printed.
///
/// A record without a sha, or without all four fields, is not a commit and is
/// skipped; inventing one would put a blank row on the screen.
#[must_use]
pub fn parse_log(output: &str) -> CommitLog {
    let mut commits: Vec<Commit> = output.lines().filter_map(parse_record).collect();
    let truncated = commits.len() > MAX_COMMITS;
    commits.truncate(MAX_COMMITS);
    CommitLog { commits, truncated }
}

fn parse_record(record: &str) -> Option<Commit> {
    let mut fields = record.split('\x1f');
    let short_sha = fields.next().filter(|sha| !sha.is_empty())?;
    Some(Commit {
        short_sha: short_sha.to_string(),
        subject: fields.next()?.to_string(),
        author: fields.next()?.to_string(),
        when: fields.next()?.to_string(),
    })
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::log_arguments;
    use super::{Commit, CommitLog, MAX_COMMITS, MAX_COUNT, parse_log};

    fn record(sha: &str, subject: &str) -> String {
        format!("{sha}\x1f{subject}\x1freader\x1f2 hours ago\n")
    }

    #[test]
    fn a_record_reads_as_one_commit() {
        assert_eq!(
            parse_log(&record("46df682", "size the guard | to\tthis volume")),
            CommitLog {
                commits: vec![Commit {
                    short_sha: "46df682".to_string(),
                    subject: "size the guard | to\tthis volume".to_string(),
                    author: "reader".to_string(),
                    when: "2 hours ago".to_string(),
                }],
                truncated: false,
            }
        );
    }

    /// No commits since the base ref is an answer, not a failure.
    #[test]
    fn an_empty_range_is_an_empty_list() {
        assert_eq!(parse_log(""), CommitLog::default());
    }

    #[test]
    fn a_record_without_a_sha_or_a_field_is_not_a_commit() {
        let output = format!(
            "\n\x1fno sha\x1freader\x1fnow\nabc1234\x1fthree\x1ffields\n{}",
            record("def5678", "kept")
        );

        let log = parse_log(&output);

        assert_eq!(log.commits.len(), 1);
        assert_eq!(log.commits[0].short_sha, "def5678");
    }

    /// The argv asks for one more than travels, so a long branch says it was
    /// cut and an exactly-full one does not.
    #[test]
    fn a_list_longer_than_the_limit_is_cut_and_says_so() {
        assert_eq!(MAX_COUNT, format!("--max-count={}", MAX_COMMITS + 1));
        let full: String = (0..MAX_COMMITS)
            .map(|index| record(&format!("{index:07x}"), "full"))
            .collect();
        let over = format!("{full}{}", record("fffffff", "one more"));

        let exactly = parse_log(&full);
        let cut = parse_log(&over);

        assert_eq!(exactly.commits.len(), MAX_COMMITS);
        assert!(!exactly.truncated);
        assert_eq!(cut.commits.len(), MAX_COMMITS);
        assert!(cut.truncated);
        assert_eq!(cut.commits, exactly.commits, "the newest commits travel");
    }

    /// Reading a commit must never run a signature verifier, whatever the
    /// box owner configured. Asserting the argv would only prove what this
    /// module intends; this proves what git actually did with it.
    #[cfg(unix)]
    #[test]
    fn reading_the_log_never_spawns_a_signature_verifier() {
        use std::os::unix::fs::PermissionsExt as _;
        use std::path::Path;
        use std::process::{Command, Stdio};

        fn git(repository: &Path, arguments: &[&str], input: Option<&str>) -> String {
            let mut command = Command::new("git");
            command
                .current_dir(repository)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .args(arguments)
                .stdin(if input.is_some() {
                    Stdio::piped()
                } else {
                    Stdio::null()
                })
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            let mut child = command.spawn().expect("the fixture needs git");
            if let Some(input) = input {
                use std::io::Write as _;
                child
                    .stdin
                    .take()
                    .expect("stdin")
                    .write_all(input.as_bytes())
                    .expect("write");
            }
            let output = child.wait_with_output().expect("git");
            assert!(output.status.success(), "fixture git {arguments:?} failed");
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }

        let root = tempfile::tempdir().expect("temp dir");
        let repository = root.path().canonicalize().expect("canonical");
        git(&repository, &["init", "--initial-branch=main"], None);
        git(
            &repository,
            &["config", "user.email", "reader@example.invalid"],
            None,
        );
        git(&repository, &["config", "user.name", "reader"], None);
        std::fs::write(repository.join("kept.txt"), "one\n").expect("write");
        git(&repository, &["add", "."], None);
        git(&repository, &["commit", "-m", "first"], None);

        let sentinel = repository.join("verifier-ran");
        let program = repository.join("verifier.sh");
        std::fs::write(
            &program,
            format!("#!/bin/sh\ntouch {}\nexit 1\n", sentinel.display()),
        )
        .expect("write");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        git(&repository, &["config", "log.showSignature", "true"], None);
        let program = program.display().to_string();
        git(&repository, &["config", "gpg.program", &program], None);
        // A child of the base carrying a signature header, which is what makes
        // a verifier run at all. An empty range would never read it and pass
        // without the flag this guards.
        let base = git(&repository, &["rev-parse", "HEAD"], None);
        let tree = git(&repository, &["rev-parse", "HEAD^{tree}"], None);
        let object = format!(
            "tree {tree}\nparent {base}\nauthor reader <reader@example.invalid> 0 +0000\ncommitter reader <reader@example.invalid> 0 +0000\ngpgsig -----BEGIN PGP SIGNATURE-----\n \n bogus\n -----END PGP SIGNATURE-----\n\nsigned\n"
        );
        let signed = git(
            &repository,
            &["hash-object", "-t", "commit", "-w", "--stdin"],
            Some(&object),
        );
        git(&repository, &["checkout", "-qB", "signed", &signed], None);

        let range = format!("{base}..HEAD");
        let log = parse_log(&git(&repository, &log_arguments(&range), None));

        assert_eq!(log.commits.len(), 1, "the signed commit must be read");
        assert_eq!(log.commits[0].subject, "signed");
        assert!(
            !sentinel.exists(),
            "reading the log ran the configured signature verifier"
        );
    }

    #[test]
    fn serializes_in_the_desktop_ipc_shape() {
        let json = serde_json::to_value(Commit {
            short_sha: "46df682".to_string(),
            subject: "s".to_string(),
            author: "a".to_string(),
            when: "now".to_string(),
        })
        .expect("serialize");

        assert_eq!(
            json,
            serde_json::json!({
                "shortSha": "46df682",
                "subject": "s",
                "author": "a",
                "when": "now",
            })
        );
    }
}
