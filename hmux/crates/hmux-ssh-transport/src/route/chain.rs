//! The `ssh` of every hop of a `ProxyJump` route.
//!
//! For `ProxyJump a,b` OpenSSH starts `ssh -J a -W '[%h]:%p' b` as its
//! `ProxyCommand`, and that `ssh` starts one for `a` the same way. The same
//! commands are built here one by one, so that each hop logs to a file of its
//! own (`-E`, which OpenSSH does not hand on) and a failure is read from the
//! hop it happened at (`hop_log`). The last hop's `ssh` is the one Dure
//! starts. Each other one is the `ProxyCommand` at the top of the next one's
//! profile, ahead of whatever route the person's configuration gives that hop,
//! as `-J` is. Only `-J` gives OpenSSH's `%j` and `%C` tokens the hop before, so
//! what they make of a hop's options is resolved with it and kept in the
//! profile too. What `ssh -G` does not resolve is the exception: an
//! `IdentityFile`, a `CertificateFile` or a `KnownHostsCommand` with one of
//! them, and a `Match exec` whose command tests one.
//!
//! A hop can take a route of its own: where `b` is the only hop listed and the
//! configuration sends `b` through `a`, the chain is `a,b` too. Only the first
//! hop of a list can, since OpenSSH reaches each later one through the one
//! before it. Those hops are read here ([`every_hop`]), so they are checked
//! and named like the listed ones.

use super::hop_log::HopLog;
use super::proxy::{Profile, Tokens, expand};
use super::resolve::{JumpHost, Proxy, Questions};
use crate::session::SshEndpoint;
use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

/// More hops than any route takes: a configuration that sends a hop through
/// itself, which `ssh` refuses as well.
const MAX_HOPS: usize = 16;

/// What a hop's `ssh` logs: whether it dialled, logged in or shares a
/// connection, and why it failed.
const LOG_LEVEL: &str = "LogLevel=DEBUG1";
/// The `-W` target of a hop that carries the next one's connection: its
/// tokens are that hop's address, as the `ssh` it is a `ProxyCommand` for
/// resolves it.
const NEXT_HOP: &str = "[%h]:%p";

fn log_name(at: usize) -> String {
    format!("hop-{at}.log")
}

fn config_name(at: usize) -> String {
    format!("hop-{at}.conf")
}

/// Every name a chain gives a file in its route's folder.
pub(super) fn file_names() -> impl Iterator<Item = String> {
    (0..MAX_HOPS).flat_map(|at| [log_name(at), config_name(at)])
}

/// Every hop of the `ProxyJump` list `listed`, whose tokens are expanded, in
/// the order they are taken.
pub(super) fn every_hop(
    listed: String,
    questions: &Questions<'_>,
) -> Result<Vec<JumpHost>, String> {
    let mut listed = listed;
    loop {
        let mut hops = JumpHost::list(&listed)?;
        if hops.len() > MAX_HOPS {
            return Err(format!("it goes through more than {MAX_HOPS} jump hosts"));
        }
        let Some(first) = hops.first_mut() else {
            return Ok(hops);
        };
        let mut resolution = questions.about_hop(first)?;
        let Some(Proxy::Jump(own)) = resolution.proxy.take() else {
            first.may_share = resolution.control_path.is_some();
            for hop in &mut hops[1..] {
                let resolution = questions.about_hop(hop)?;
                hop.may_share = resolution.control_path.is_some();
                hop.tied_options = resolution.tied_to_the_way();
            }
            return Ok(hops);
        };
        let tokens = Tokens {
            endpoint: &resolution.endpoint(),
            user: &resolution.user,
            alias: &first.destination,
        };
        listed = format!("{},{listed}", expand(&own, &tokens)?);
    }
}

/// The command whose standard input and output reach `endpoint` through
/// `hops`, and where each of them logs.
pub(super) fn command(
    program: &Path,
    profile: &Profile,
    hops: &[JumpHost],
    endpoint: &SshEndpoint,
) -> Result<(Command, Vec<HopLog>), String> {
    let (last, earlier) = hops.split_last().ok_or("the route names no jump host")?;
    let mut logs = Vec::with_capacity(hops.len());
    let mut before = None;
    let mut arguments = |at: usize, hop: &JumpHost, before: Option<&str>, target: &str| {
        let log = profile.path(&log_name(at));
        let config = match before {
            Some(command) => profile.through(&config_name(at), command, &hop.tied_options)?,
            None => profile.config().to_path_buf(),
        };
        let arguments = hop_arguments(&config, &log, hop, target);
        logs.push(HopLog {
            name: hop.written.clone(),
            path: log,
            may_share: hop.may_share,
        });
        Ok::<_, String>(arguments)
    };
    for (at, hop) in earlier.iter().enumerate() {
        let words = arguments(at, hop, before.as_deref(), NEXT_HOP)?;
        before = Some(proxy_command(program, &words)?);
    }
    let target = format!("[{}]:{}", endpoint.host, endpoint.port);
    let words = arguments(earlier.len(), last, before.as_deref(), &target)?;
    let mut command = Command::new(program);
    command.args(words);
    Ok((command, logs))
}

/// The arguments of the `ssh` that logs in to `hop` and carries a connection
/// on to `target`.
fn hop_arguments(config: &Path, log: &Path, hop: &JumpHost, target: &str) -> Vec<OsString> {
    let mut arguments: Vec<OsString> = vec![
        "-F".into(),
        config.into(),
        "-E".into(),
        log.into(),
        "-o".into(),
        LOG_LEVEL.into(),
    ];
    if let Some(user) = &hop.user {
        arguments.extend(["-l".into(), user.into()]);
    }
    if let Some(port) = &hop.port {
        arguments.extend(["-p".into(), port.into()]);
    }
    // The destination is never read as an option.
    arguments.extend([
        "-W".into(),
        target.into(),
        "--".into(),
        (&hop.destination).into(),
    ]);
    arguments
}

/// `program` with `arguments` as a `ProxyCommand`: each word quoted for the
/// person's shell, and each `%` doubled but for [`NEXT_HOP`]'s tokens.
fn proxy_command(program: &Path, arguments: &[OsString]) -> Result<String, String> {
    let words =
        std::iter::once(program.as_os_str()).chain(arguments.iter().map(OsString::as_os_str));
    words
        .map(|word| {
            let word = word
                .to_str()
                .filter(|word| !word.contains(char::is_control))
                .ok_or_else(|| {
                    format!("{} cannot be written to a profile", word.to_string_lossy())
                })?;
            let quoted = format!("'{}'", word.replace('\'', "'\\''"));
            Ok(if word == NEXT_HOP {
                quoted
            } else {
                quoted.replace('%', "%%")
            })
        })
        .collect::<Result<Vec<_>, String>>()
        .map(|words| words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route::{OpenSsh, RouteFolders};

    fn arguments(hop: &str) -> Vec<String> {
        hop_arguments(
            Path::new("/p/config"),
            Path::new("/p/hop-0.log"),
            &JumpHost::parse(hop).unwrap(),
            "[10.0.0.5]:2222",
        )
        .into_iter()
        .map(|argument| argument.into_string().unwrap())
        .collect()
    }

    #[test]
    fn builds_the_command_openssh_builds_for_one_hop_with_a_log_of_its_own() {
        let own = [
            "-F",
            "/p/config",
            "-E",
            "/p/hop-0.log",
            "-o",
            "LogLevel=DEBUG1",
        ];
        for (hop, login) in [
            ("bastion", vec!["-W", "[10.0.0.5]:2222", "--", "bastion"]),
            (
                "ops@bastion:2200",
                vec![
                    "-l",
                    "ops",
                    "-p",
                    "2200",
                    "-W",
                    "[10.0.0.5]:2222",
                    "--",
                    "bastion",
                ],
            ),
            (
                "[fd00::1]:2200",
                vec!["-p", "2200", "-W", "[10.0.0.5]:2222", "--", "fd00::1"],
            ),
            (
                "ssh://ops@second:2200",
                vec!["-W", "[10.0.0.5]:2222", "--", "ssh://ops@second:2200"],
            ),
        ] {
            assert_eq!(arguments(hop), [own.to_vec(), login].concat(), "{hop}");
        }
    }

    #[test]
    fn reaches_each_hop_through_the_one_before_it() {
        let profile = Profile::write(&OpenSsh::new("ssh", "/nonexistent/config")).unwrap();
        let parsed = JumpHost::list("first,ssh://ops@second:2200").unwrap();
        assert_eq!(parsed[1].destination, "ssh://ops@second:2200");
        let mut hops = JumpHost::list("first,ops@second,[fd00::1]:2200").unwrap();
        hops[1].tied_options = vec!["ControlPath \"/cm-5b9a\"".into()];
        let endpoint = SshEndpoint {
            host: "10.0.0.5".into(),
            port: 2222,
        };
        let (command, logs) = command(Path::new("ssh"), &profile, &hops, &endpoint).unwrap();
        let place = |name: &str| profile.path(name).to_str().unwrap().to_string();
        let words: Vec<&str> = command
            .get_args()
            .map(|word| word.to_str().unwrap())
            .collect();
        assert_eq!(
            words,
            [
                "-F",
                &place("hop-2.conf"),
                "-E",
                &place("hop-2.log"),
                "-o",
                "LogLevel=DEBUG1",
                "-p",
                "2200",
                "-W",
                "[10.0.0.5]:2222",
                "--",
                "fd00::1",
            ]
        );
        let route_of = |name: &str| {
            let text = std::fs::read_to_string(profile.path(name)).unwrap();
            let rules = std::fs::read_to_string(profile.config()).unwrap();
            text.strip_suffix(&rules)
                .expect("a hop keeps the route's rules")
                .trim_end()
                .to_string()
        };
        assert_eq!(
            route_of("hop-2.conf"),
            format!(
                "ProxyCommand 'ssh' '-F' '{}' '-E' '{}' '-o' 'LogLevel=DEBUG1' '-l' 'ops' \
                 '-W' '[%h]:%p' '--' 'second'\nProxyUseFdpass no",
                place("hop-1.conf"),
                place("hop-1.log"),
            )
        );
        assert_eq!(
            route_of("hop-1.conf"),
            format!(
                "ProxyCommand 'ssh' '-F' '{}' '-E' '{}' '-o' 'LogLevel=DEBUG1' \
                 '-W' '[%h]:%p' '--' 'first'\nProxyUseFdpass no\nControlPath \"/cm-5b9a\"",
                profile.config().display(),
                place("hop-0.log"),
            )
        );
        let names: Vec<&str> = logs.iter().map(|log| log.name.as_str()).collect();
        assert_eq!(names, ["first", "ops@second", "[fd00::1]:2200"]);

        // A program that removes left folders knows this one, and all in it.
        let folders = RouteFolders::of_this_account();
        let folder = profile.config().parent().unwrap();
        assert_eq!(folder.parent(), Some(folders.parent.as_path()));
        let name = folder.file_name().unwrap().to_str().unwrap();
        let random = name.strip_prefix(folders.prefix).unwrap();
        assert!(random.len() == 6 && random.bytes().all(|byte| byte.is_ascii_alphanumeric()));
        let held = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .chain(logs.iter().map(|log| {
                let name = log.path.file_name().unwrap();
                name.to_str().unwrap().to_string()
            }));
        for file in held {
            assert!(folders.files.contains(&file), "{file}");
        }
    }

    #[test]
    fn refuses_a_hop_that_is_not_an_address() {
        for hops in [
            "",
            "a,",
            "bastion:ssh",
            "-bastion",
            "-oProxyCommand=x",
            "bastion,-oProxyCommand=x",
            "ops@-oProxyCommand=x",
            "ssh://-oProxyCommand=x",
            "ssh://ops@-oProxyCommand=x",
            "-l@bastion",
            "[fd00::1",
        ] {
            assert!(JumpHost::list(hops).is_err(), "{hops:?}");
        }
    }

    #[test]
    fn a_word_reaches_the_shell_and_openssh_whole() {
        let words = ["/tmp/it's 100%/hop".into(), "-W".into(), NEXT_HOP.into()];
        assert_eq!(
            proxy_command(Path::new("/opt/my ssh"), &words).unwrap(),
            "'/opt/my ssh' '/tmp/it'\\''s 100%%/hop' '-W' '[%h]:%p'"
        );
        assert!(proxy_command(Path::new("ssh"), &["a\nb".into()]).is_err());
    }
}
