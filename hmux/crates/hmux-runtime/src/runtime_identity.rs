use hebbian_process_sampler::{
    DEFAULT_FRESHNESS, SharedProcessSampler, foreground_process_argv, process_cwd,
};
use hmux_host::local_protocol::AgentProvider;
use hmux_host::terminal_replay::{AgentIdentityObservation, ExecutionLocationObservation};
use std::time::{Duration, Instant};

const MAX_CWD_BYTES: usize = 4096;
/// How often the Host inspects its provider's processes.
pub const INSPECTION_INTERVAL: Duration = Duration::from_millis(750);
/// How long a finding of no agent stays current: two inspections plus the
/// age of the cached process table it read. A finding read from an older
/// table only makes a starting agent keep less of its program status.
const FINDING_LIFETIME: Duration = INSPECTION_INTERVAL
    .saturating_mul(2)
    .saturating_add(DEFAULT_FRESHNESS);

/// The Host's identity observation for what inspection found at `now`.
pub fn identity_observation(
    agent: Option<AgentProvider>,
    now: Instant,
) -> AgentIdentityObservation {
    AgentIdentityObservation::process_inspection(agent).current_until(now + FINDING_LIFETIME)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeIdentity {
    pub cwd: Option<String>,
    pub agent: Option<AgentProvider>,
    pub execution_location: Option<ExecutionLocationObservation>,
}

pub fn inspect(root_pid: u32, sampler: &SharedProcessSampler) -> Option<RuntimeIdentity> {
    if root_pid == 0 {
        return None;
    }
    let agent = sampler.agent_process(root_pid).ok()?;
    let cwd = agent
        .as_ref()
        .and_then(|process| process_cwd(process.pid))
        .or_else(|| process_cwd(root_pid))
        .and_then(|path| path.into_os_string().into_string().ok())
        .filter(|path| path.len() <= MAX_CWD_BYTES && !path.chars().any(char::is_control));
    let execution_location = sampler
        .foreground_process(root_pid)
        .ok()
        .flatten()
        .and_then(foreground_process_argv)
        .map(|arguments| execution_location_from_argv(&arguments));
    Some(RuntimeIdentity {
        cwd,
        agent: agent.map(|process| process.provider),
        execution_location,
    })
}

fn execution_location_from_argv(arguments: &[String]) -> ExecutionLocationObservation {
    ssh_target_from_argv(arguments).map_or_else(
        ExecutionLocationObservation::local,
        ExecutionLocationObservation::ssh,
    )
}

/// Project an OpenSSH client argument vector to its remote destination.
///
/// Unknown options and transport-only modes fail closed so a background
/// tunnel or local query cannot masquerade as an interactive remote shell.
fn ssh_target_from_argv(arguments: &[String]) -> Option<String> {
    let executable = arguments.first()?.rsplit('/').next()?;
    if executable != "ssh" {
        return None;
    }

    let mut index = 1;
    let mut login_name: Option<&str> = None;
    while index < arguments.len() {
        let argument = arguments[index].as_str();
        if argument == "--" {
            index += 1;
            break;
        }
        if argument == "-" || !argument.starts_with('-') {
            break;
        }

        let options = argument[1..].char_indices();
        for (offset, option) in options {
            if matches!(option, 'G' | 'N' | 'O' | 'Q' | 'V' | 'W') {
                return None;
            }
            if ssh_option_without_value(option) {
                continue;
            }
            if !ssh_option_requires_value(option) {
                return None;
            }

            let value_offset = 1 + offset + option.len_utf8();
            let attached = &argument[value_offset..];
            let value = if attached.is_empty() {
                index += 1;
                arguments.get(index)?.as_str()
            } else {
                attached
            };
            if value.is_empty() || value.chars().any(char::is_control) {
                return None;
            }
            if option == 'l' {
                login_name = Some(value);
            }
            break;
        }
        index += 1;
    }

    let destination = arguments.get(index)?.trim();
    if destination.is_empty()
        || destination.starts_with('-')
        || destination.len() > 512
        || destination
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return None;
    }
    let target = if let Some(login_name) =
        login_name.filter(|_| !destination.contains('@') && !destination.starts_with("ssh://"))
    {
        format!("{login_name}@{destination}")
    } else {
        destination.to_string()
    };
    (target.len() <= 512).then_some(target)
}

fn ssh_option_without_value(option: char) -> bool {
    matches!(
        option,
        '4' | '6'
            | 'A'
            | 'a'
            | 'C'
            | 'f'
            | 'g'
            | 'K'
            | 'k'
            | 'M'
            | 'n'
            | 'q'
            | 's'
            | 'T'
            | 't'
            | 'v'
            | 'X'
            | 'x'
            | 'Y'
            | 'y'
    )
}

fn ssh_option_requires_value(option: char) -> bool {
    matches!(
        option,
        'B' | 'b'
            | 'c'
            | 'D'
            | 'E'
            | 'e'
            | 'F'
            | 'I'
            | 'i'
            | 'J'
            | 'L'
            | 'l'
            | 'm'
            | 'o'
            | 'P'
            | 'p'
            | 'R'
            | 'S'
            | 'w'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn foreground_interactive_ssh_is_remote_and_ordinary_processes_are_local() {
        assert_eq!(
            execution_location_from_argv(&argv(&["ssh", "rts@211.181.122.124"])),
            ExecutionLocationObservation::ssh("rts@211.181.122.124")
        );
        assert_eq!(
            execution_location_from_argv(&argv(&["/bin/zsh", "-l"])),
            ExecutionLocationObservation::local()
        );
    }

    #[test]
    fn transport_only_or_malformed_ssh_fails_closed_to_local() {
        for arguments in [
            argv(&["ssh", "-N", "tunnel.example"]),
            argv(&["ssh", "-W", "target:22", "jump.example"]),
            argv(&["ssh", "-unknown", "host.example"]),
        ] {
            assert_eq!(
                execution_location_from_argv(&arguments),
                ExecutionLocationObservation::local()
            );
        }
    }

    #[test]
    fn ssh_target_parser_handles_options_and_fails_closed() {
        assert_eq!(
            ssh_target_from_argv(&argv(&["/usr/bin/ssh", "rts@211.181.122.124"])),
            Some("rts@211.181.122.124".into()),
        );
        assert_eq!(
            ssh_target_from_argv(&argv(&[
                "ssh",
                "-vv",
                "-p",
                "2222",
                "-loperator",
                "build-box",
            ])),
            Some("operator@build-box".into()),
        );
        assert_eq!(
            ssh_target_from_argv(&argv(&["ssh", "-o", "ServerAliveInterval=30", "desk-a"])),
            Some("desk-a".into()),
        );
        assert_eq!(
            ssh_target_from_argv(&argv(&["ssh", "-N", "-L", "8080:localhost:80", "desk-a"])),
            None,
        );
        assert_eq!(
            ssh_target_from_argv(&argv(&["ssh", "--unknown", "desk-a"])),
            None,
        );
        assert_eq!(ssh_target_from_argv(&argv(&["ssh", "-p"])), None,);
    }
}
