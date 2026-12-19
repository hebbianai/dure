//! The one spelling of "run the gateway on that box".
//!
//! Two places need this string and they are in different crates: `hmux pair`
//! writes it into `authorized_keys` as a forced command, and a relay client
//! sends it as the SSH exec command. They were separate literals, and one of
//! them named the binary without a path.
//!
//! On a host where the forced command applies that difference is invisible,
//! because sshd discards whatever the client asked for and runs the pinned line
//! instead. It stops being invisible the moment something else authenticates
//! the connection — Tailscale SSH is the case that found this, since it serves
//! the session itself and never reads `authorized_keys`. There the client's own
//! string is what runs, `hmux` is not on a non-interactive `PATH`, and the
//! session dies with `command not found` after authenticating perfectly.
//!
//! Observed 2026-07-29 against a real tailnet host: identical phone, identical
//! paired key, worked on the plain-sshd server and failed on the Tailscale one.
//!
//! So the invocation is absolute, and it is one constant rather than two equal
//! ones. Two literals that must match are a drift waiting to happen, and this
//! particular drift is silent on every host anyone would think to test.
//!
//! It lives in `hmux-client` because that is what both sides already depend on.
//! The obvious alternative — have `hmux-cli` depend on `hmux-ssh-transport` —
//! would pull russh and ring into the CLI, and ring's build script needs a C
//! cross-toolchain that the musl artifact job deliberately does not have.

/// How the gateway is invoked on the session-owning box.
///
/// The program is quoted so a home directory containing a space survives the
/// remote shell, and `$HOME` is left for that shell to expand: the installing
/// side does not know the remote account's home, and hard-coding one would make
/// the line wrong for every host whose layout differs.
pub const GATEWAY_INVOCATION: &str = "\"$HOME/.local/bin/hmux\" mobile-gateway";

/// Writable controller gateway requested by an ordinary SSH exec client.
///
/// An `authorized_keys` forced command may deliberately replace this with an
/// observer-only ceiling. In that deployment the attach is refused rather
/// than silently widening the paired key.
pub const CONTROLLER_GATEWAY_INVOCATION: &str =
    "\"$HOME/.local/bin/hmux\" mobile-gateway --role controller";

/// The gateway option by which our own programs say who opened it. The
/// gateway's command line is the one thing a phone's key fixes and its phone
/// can't change, so this is where that is said.
pub const LOGIN_OPTION: &str = "--login";

/// `--login person`: the person, as the desktop app and the CLI open the
/// gateway over the person's own login for themselves.
pub const PERSON_LOGIN: &str = "person";

/// `--login phone`: a phone, as a computer's phone hub opens a gateway for
/// one: its own gateway, or one on another Host over the person's own login.
pub const PHONE_LOGIN: &str = "phone";

/// What `hmux capabilities` lists when its gateway knows [`LOGIN_OPTION`].
pub const LOGIN_CAPABILITY: &str = "mobile_gateway_login_v1";

/// Who one of our own programs opens a gateway for, as [`LOGIN_OPTION`]
/// says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GatewayLogin {
    /// The person: the desktop app or the CLI, for itself.
    Person,
    /// A phone that a computer's phone hub serves.
    Phone,
}

impl GatewayLogin {
    /// The value of [`LOGIN_OPTION`] that names this login.
    #[must_use]
    pub const fn spelling(self) -> &'static str {
        match self {
            Self::Person => PERSON_LOGIN,
            Self::Phone => PHONE_LOGIN,
        }
    }
}

/// The exec command one of our own programs sends over the person's own
/// login to run the gateway for `login`.
///
/// A server's Hmux can be older than the program asking: nothing installs it
/// before a connection, and an older gateway refuses an option it doesn't
/// know. So the command asks the Hmux it is about to run, on the server and in
/// the same exec, and says who the gateway is for only to one that lists
/// [`LOGIN_CAPABILITY`]. To any other it is the plain invocation, which an
/// older gateway serves as before.
///
/// The script is handed to `sh` in single quotes holding no quote, backslash
/// or `!`, so a login shell that isn't POSIX passes it on unchanged. Only
/// `hmux capabilities` runs before the gateway, and it reads no input: the
/// client's first document still reaches the gateway.
#[must_use]
pub fn gateway_invocation_for(login: GatewayLogin, writable: bool) -> String {
    let plain = if writable {
        CONTROLLER_GATEWAY_INVOCATION
    } else {
        GATEWAY_INVOCATION
    };
    format!(
        "sh -c 'if {CAPABILITIES} 2>/dev/null | grep -qx {LOGIN_CAPABILITY}; \
         then exec {plain} {LOGIN_OPTION} {spelling}; fi; exec {plain}'",
        CAPABILITIES = PLAIN_CAPABILITIES_INVOCATION,
        spelling = login.spelling(),
    )
}

/// `hmux capabilities` without `--json`: one capability a line, what `grep -x`
/// reads.
const PLAIN_CAPABILITIES_INVOCATION: &str = "\"$HOME/.local/bin/hmux\" capabilities";

/// The forced command for one pairing's two choices.
///
/// Composed here rather than spelled at each call site for the reason this
/// module exists: the string is what sshd runs, and a near-miss written by hand
/// is a line that looks right and grants something else. Four combinations of
/// two answers is exactly the kind of table that goes stale as four constants.
///
/// `writable` is the phone typing rather than watching. `allow_create` is the
/// phone starting a session on that box rather than only reaching the ones that
/// already run — the two are separate questions, and a phone that may type but
/// not start is a coherent (and, until the owner asked otherwise, the only)
/// deployment.
#[must_use]
pub fn pairing_invocation(writable: bool, allow_create: bool) -> String {
    let mut invocation = if writable {
        CONTROLLER_GATEWAY_INVOCATION.to_string()
    } else {
        GATEWAY_INVOCATION.to_string()
    };
    if allow_create {
        invocation.push_str(" --allow-create");
    }
    invocation
}

/// Read-only CLI identity/capability census on the execution host.
///
/// This uses the same absolute installation boundary as the gateway. A forced
/// command is allowed to replace it; callers must then treat the non-JSON or
/// timed-out result as a typed defer, never as installation authority.
pub const CAPABILITIES_INVOCATION: &str = "\"$HOME/.local/bin/hmux\" capabilities --json";

/// Where an installation links the runtime beside the CLI, relative to the
/// remote account's home. A probe that resolves the home itself joins it
/// there; everything else runs it through [`runtime_invocation`].
pub const RUNTIME_HOME_PATH: &str = ".local/bin/hmux-runtime";

/// One runtime subcommand on the session-owning box — a private broker or
/// the build-info probe — through the same absolute, quoted installation
/// boundary as the gateway.
#[must_use]
pub fn runtime_invocation(subcommand: &str) -> String {
    format!("\"$HOME/{RUNTIME_HOME_PATH}\" --no-autostart {subcommand}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The four lines one pairing can write. Spelled out because each is a
    /// string sshd executes, and a flag that lands in the wrong order or with
    /// the wrong spacing is a line that runs something else.
    #[test]
    fn a_pairing_composes_exactly_the_line_its_two_answers_mean() {
        assert_eq!(pairing_invocation(false, false), GATEWAY_INVOCATION);
        assert_eq!(
            pairing_invocation(true, false),
            CONTROLLER_GATEWAY_INVOCATION
        );
        assert_eq!(
            pairing_invocation(false, true),
            format!("{GATEWAY_INVOCATION} --allow-create")
        );
        assert_eq!(
            pairing_invocation(true, true),
            format!("{CONTROLLER_GATEWAY_INVOCATION} --allow-create")
        );
    }

    /// The property that matters is not the spelling, it is that the program is
    /// reachable without a `PATH`. A relative name here is the bug this module
    /// exists to prevent, and it only shows up on hosts that bypass the forced
    /// command.
    #[test]
    fn the_program_is_absolute_so_it_does_not_depend_on_path() {
        let program = GATEWAY_INVOCATION
            .split_ascii_whitespace()
            .next()
            .expect("the invocation must name a program");
        let unquoted = program.trim_matches('"');
        assert!(
            unquoted.starts_with('/') || unquoted.starts_with("$HOME/"),
            "the program must resolve without PATH, got {program}"
        );
        assert!(
            program.starts_with('"') && program.ends_with('"'),
            "the program must stay quoted so a home directory with a space survives, got {program}"
        );
    }

    /// A forced command replaces the client's argv wholesale, so anything this
    /// line requires and does not supply can never be supplied by the phone.
    #[test]
    fn the_invocation_carries_no_arguments_the_caller_would_have_to_add() {
        let arguments: Vec<&str> = GATEWAY_INVOCATION
            .split_ascii_whitespace()
            .skip(1)
            .collect();
        assert_eq!(
            arguments,
            vec!["mobile-gateway"],
            "the subcommand and nothing else: every other argument would be one \
             a forced-command client cannot append"
        );
    }

    /// Runs `invocation` as a login shell would, in a home whose
    /// `.local/bin/hmux` is `stand_in`, with `input` on stdin. Returns the
    /// arguments the stand-in was run with as the gateway, and what it read.
    #[cfg(unix)]
    fn run_invocation(invocation: &str, stand_in: &str, input: &str) -> (String, String) {
        use std::io::Write as _;
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        write_executable(&bin.join("hmux"), stand_in);
        let mut shell = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(invocation)
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", "/usr/bin:/bin")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        shell
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        assert!(shell.wait().unwrap().success(), "{invocation}");
        let read = |name: &str| std::fs::read_to_string(home.path().join(name)).unwrap_or_default();
        (read("argv").trim().to_string(), read("stdin"))
    }

    /// Writes `script` to `path` as an owner-only executable. Another process
    /// writes it: a write handle open here could leak into a sibling test's
    /// child and make running it fail with ETXTBSY on Linux.
    #[cfg(unix)]
    fn write_executable(path: &std::path::Path, script: &str) {
        let written = std::process::Command::new("/bin/sh")
            .args(["-c", r#"printf '%s' "$1" > "$2" && chmod 700 "$2""#, "sh"])
            .arg(script)
            .arg(path)
            .status()
            .unwrap();
        assert!(written.success());
    }

    /// A stand-in Hmux: `capabilities` lists `capabilities`, and the gateway
    /// records its arguments and its input, refusing `--login` as an older
    /// gateway does unless it lists the capability.
    #[cfg(unix)]
    fn stand_in(capabilities: &str) -> String {
        let knows = capabilities.lines().any(|line| line == LOGIN_CAPABILITY);
        format!(
            "#!/bin/sh\n\
             if [ \"$1\" = capabilities ]; then printf '%s\\n' '{capabilities}'; exit 0; fi\n\
             case \" $* \" in *' --login '*) [ {knows} = true ] || exit 2 ;; esac\n\
             printf '%s ' \"$@\" > \"$HOME/argv\"\n\
             cat > \"$HOME/stdin\"\n"
        )
    }

    /// Our own programs say who they open the gateway for to a gateway that
    /// knows how, and to an older one run the plain invocation they always
    /// ran — for the person and for a phone, for watching and for typing, and
    /// with the client's input reaching the gateway whole.
    #[cfg(unix)]
    #[test]
    fn a_gateway_hears_who_it_is_opened_for_only_from_an_hmux_that_knows_it() {
        let current = stand_in(&format!("pairing_v1\n{LOGIN_CAPABILITY}"));
        let older = stand_in("pairing_v1\nsession_liveness_v1");
        // Older still: no `capabilities` at all, which fails and is not an
        // answer.
        let oldest = "#!/bin/sh\n\
                      [ \"$1\" = capabilities ] && exit 2\n\
                      printf '%s ' \"$@\" > \"$HOME/argv\"\n\
                      cat > \"$HOME/stdin\"\n";
        for (login, spelling) in [
            (GatewayLogin::Person, "person"),
            (GatewayLogin::Phone, "phone"),
        ] {
            for (writable, role) in [(false, ""), (true, " --role controller")] {
                let invocation = gateway_invocation_for(login, writable);
                assert_eq!(
                    run_invocation(&invocation, &current, "first document"),
                    (
                        format!("mobile-gateway{role} --login {spelling}"),
                        "first document".to_string()
                    ),
                    "{invocation}"
                );
                for stand_in in [older.as_str(), oldest] {
                    assert_eq!(
                        run_invocation(&invocation, stand_in, "first document"),
                        (
                            format!("mobile-gateway{role}"),
                            "first document".to_string()
                        ),
                        "{invocation}"
                    );
                }
            }
        }
    }

    /// What reaches the login shell holds nothing a shell other than `sh`
    /// would read differently inside single quotes.
    #[test]
    fn the_login_script_survives_any_login_shell() {
        for login in [GatewayLogin::Person, GatewayLogin::Phone] {
            for writable in [false, true] {
                let invocation = gateway_invocation_for(login, writable);
                let script = invocation
                    .strip_prefix("sh -c '")
                    .and_then(|rest| rest.strip_suffix('\''))
                    .expect("one single-quoted script for sh");
                for special in ['\'', '\\', '!', '\n'] {
                    assert!(!script.contains(special), "{special:?} in {script}");
                }
            }
        }
    }

    #[test]
    fn the_controller_invocation_requests_the_explicit_writable_ceiling() {
        assert_eq!(
            CONTROLLER_GATEWAY_INVOCATION,
            format!("{GATEWAY_INVOCATION} --role controller")
        );
    }

    #[test]
    fn capability_preflight_is_absolute_and_read_only() {
        assert_eq!(
            CAPABILITIES_INVOCATION,
            "\"$HOME/.local/bin/hmux\" capabilities --json"
        );
        assert!(!CAPABILITIES_INVOCATION.contains("install"));
        assert!(!CAPABILITIES_INVOCATION.contains("upgrade"));
    }

    /// Spelled out for the same reason as the pairing lines: this is the
    /// string the remote shell runs for every broker call and build probe.
    #[test]
    fn a_runtime_subcommand_runs_the_installed_runtime_by_absolute_path() {
        assert_eq!(
            runtime_invocation("hmux-build-info"),
            "\"$HOME/.local/bin/hmux-runtime\" --no-autostart hmux-build-info"
        );
    }
}
