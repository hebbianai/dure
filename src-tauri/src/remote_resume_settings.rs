//! The model and effort an agent on an SSH server goes on with when the app
//! restarts it (#4526). Its conversation is on the server, so the `hmux` the
//! app keeps there reads it and answers with these alone.

use crate::remote_hmux_install::RemoteHmuxRuntimeLocation;
use dure_app::{AgentSpawnEffortSelectionV1, AgentSpawnModelSelectionV1, ProviderIdV1};
use dure_provider_adapter::native_provider_resume_command_selection;
use dure_provider_profile::resume_settings::resumed_selection;
use dure_provider_profile::transcript::{records_turn_settings, ProviderSessionSettings};
use hmux_client::resume_launch::{
    ResumeSettings, ResumedSession, TurnSettings, RESUME_SETTINGS_SUBCOMMAND,
};

pub(crate) type Selection = (
    Option<AgentSpawnModelSelectionV1>,
    Option<AgentSpawnEffortSelectionV1>,
);

/// What the restart does to the session it names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Restart {
    /// Creates it. One that may run already is asked for exactly as it was:
    /// Hmux would replace a running session whose request changed.
    Create,
    /// Replaces it with a new one.
    Replace,
}

/// `None` when the server's Hmux is too old to say: the restart then goes on
/// without them, and the app says so (#4526). Fails, before any session
/// changed, when the server can't be asked: the agent would otherwise start on
/// another model without a word.
pub(crate) fn selection(
    opts: &crate::ssh::SshOptions,
    runtime: &RemoteHmuxRuntimeLocation,
    resumed: ResumedSession<'_>,
    restart: Restart,
) -> Result<Option<Selection>, String> {
    selection_with(runtime, resumed, restart, |command| {
        crate::ssh::exec_once(opts, command)
    })
}

fn selection_with(
    runtime: &RemoteHmuxRuntimeLocation,
    resumed: ResumedSession<'_>,
    restart: Restart,
    exec: impl FnOnce(&str) -> Result<crate::ssh::ExecResult, String>,
) -> Result<Option<Selection>, String> {
    if !records_turn_settings(resumed.provider_id) {
        return Ok(Some((None, None)));
    }
    let unavailable = |detail: &str| format!("remote_hmux_resume_settings_unavailable: {detail}");
    let provider =
        ProviderIdV1::new(resumed.provider_id).map_err(|error| unavailable(&error.to_string()))?;
    let command = crate::shell_words::join([
        runtime.cli().map_err(|error| unavailable(&error))?.as_str(),
        RESUME_SETTINGS_SUBCOMMAND,
        &format!("--workspace={}", resumed.workspace_id),
        &format!("--session={}", resumed.session_id),
        &format!("--provider={}", resumed.provider_id),
        &format!("--conversation={}", resumed.conversation_id),
    ]);
    let result = exec(&command).map_err(|error| unavailable(&error))?;
    // An Hmux from before the command, or from before it read this provider's
    // records.
    if result.code == 2 && result.stderr.contains("unrecognized subcommand")
        || result.code != 0 && result.stderr.contains("settings are unsupported")
    {
        return Ok(None);
    }
    if result.code != 0 {
        return Err(unavailable(result.stderr.trim()));
    }
    let answer: ResumeSettings = serde_json::from_str(result.stdout.trim())
        .map_err(|error| unavailable(&error.to_string()))?;
    Ok(Some(select(&provider, answer, restart)))
}

fn select(provider: &ProviderIdV1, answer: ResumeSettings, restart: Restart) -> Selection {
    let (may_run, recorded) = answer.launch.map_or((false, Vec::new()), |launch| {
        (launch.may_run, launch.command)
    });
    if may_run && restart == Restart::Create {
        return native_provider_resume_command_selection(provider, &recorded);
    }
    let settings = |turn: TurnSettings| ProviderSessionSettings {
        model: turn.model,
        effort: turn.effort,
    };
    resumed_selection(
        provider,
        &recorded,
        &settings(answer.since_launch),
        &settings(answer.latest),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmux_client::MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER as CONVERSATION;

    fn asked(
        provider_id: &str,
        restart: Restart,
        code: i32,
        stdout: serde_json::Value,
    ) -> Result<(Option<String>, Option<String>), String> {
        let runtime = RemoteHmuxRuntimeLocation::fixture("/home/a", "/home/a/v 1/bin/hmux-runtime");
        let resumed = ResumedSession {
            workspace_id: "workspace",
            session_id: "session",
            provider_id,
            conversation_id: "conversation",
        };
        selection_with(&runtime, resumed, restart, |command| {
            assert_eq!(
                command,
                "'/home/a/v 1/bin/hmux' 'internal-resume-settings' '--workspace=workspace' \
                 '--session=session' '--provider=claude' '--conversation=conversation'"
            );
            Ok(crate::ssh::ExecResult {
                code,
                stdout: format!("{stdout}\n"),
                stderr: "broken".into(),
            })
        })
        .map(|selection| {
            let (model, effort) = selection.expect("this server's Hmux can say");
            (
                model.map(|model| model.as_str().to_owned()),
                effort.map(|effort| effort.as_str().to_owned()),
            )
        })
    }

    fn answer(may_run: bool, options: &str, since_launch: Option<&str>) -> serde_json::Value {
        let line = format!("exec 'claude'{options} '--resume' '{CONVERSATION}'");
        serde_json::json!({
            "launch": { "mayRun": may_run, "command": ["/bin/sh", "-lc", line] },
            "sinceLaunch": { "model": since_launch, "effort": null },
            "latest": { "model": "claude-fable-5-2", "effort": "low" },
        })
    }

    #[test]
    fn a_restart_goes_on_with_the_latest_turn_or_a_later_pick() {
        let picked = " '--model' 'opus' '--effort' 'high'";
        for (restart, may_run) in [(Restart::Replace, true), (Restart::Create, false)] {
            let on = |options, since| asked("claude", restart, 0, answer(may_run, options, since));
            let chosen = |model: &str, effort: &str| Ok((Some(model.into()), Some(effort.into())));
            assert_eq!(on("", None), chosen("claude-fable-5-2", "low"));
            assert_eq!(on(picked, None), chosen("opus", "high"));
            assert_eq!(on(picked, Some("sonnet")), chosen("sonnet", "high"));
        }
    }

    #[test]
    fn a_create_that_may_run_already_asks_for_what_it_asked_before() {
        let again = |options| {
            let answer = answer(true, options, Some("sonnet"));
            asked("claude", Restart::Create, 0, answer).unwrap()
        };
        assert_eq!(again(""), (None, None));
        assert_eq!(again(" '--model' 'opus'"), (Some("opus".into()), None));
    }

    #[test]
    fn an_older_server_restarts_without_the_settings() {
        let runtime = RemoteHmuxRuntimeLocation::fixture("/home/a", "/home/a/bin/hmux-runtime");
        let resumed = ResumedSession {
            workspace_id: "workspace",
            session_id: "session",
            provider_id: "claude",
            conversation_id: "conversation",
        };
        for (code, stderr) in [
            // As Hmux 0.3.84 answers.
            (
                2,
                "error: unrecognized subcommand 'internal-resume-settings'\n\n\
                 Usage: hmux [OPTIONS] <COMMAND>\n",
            ),
            // As one answers that has the command but doesn't read this provider.
            (
                1,
                "hmux: error: provider session settings are unsupported\n",
            ),
        ] {
            for restart in [Restart::Create, Restart::Replace] {
                let answer = selection_with(&runtime, resumed, restart, |_| {
                    Ok(crate::ssh::ExecResult {
                        code,
                        stdout: String::new(),
                        stderr: stderr.into(),
                    })
                });
                assert!(matches!(answer, Ok(None)), "{stderr}");
            }
        }
    }

    #[test]
    fn a_server_that_cannot_answer_starts_nothing() {
        let refused = asked("claude", Restart::Replace, 1, serde_json::json!({}));
        assert_eq!(
            refused.unwrap_err(),
            "remote_hmux_resume_settings_unavailable: broken"
        );
        // A provider that records no settings is not asked about.
        let other = asked("opencode", Restart::Replace, 1, serde_json::json!({}));
        assert_eq!(other, Ok((None, None)));
    }
}
