//! Commands the person ran in Claude Code instead of writing a message, and
//! what they printed. Claude Code records each as a user record whose whole
//! text is one envelope of tags. Chat's seeded history
//! (`agent-sdk-history.mjs`, `localCommand`) reads the same envelopes.

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ClaudeLocalCommand {
    /// A command that gives the agent work, as the person typed it:
    /// `/review 88`, or one of their own or a plugin's.
    Asked(String),
    /// Input Claude Code ran itself, which asks the agent for nothing:
    /// `/compact`, `/effort max`, or `! git status` for shell input.
    Ran(String),
    /// What such input printed, which Claude Code wrote.
    Output,
}

const COMMAND_NAME_TAG: &str = "command-name";
const COMMAND_ARGS_TAG: &str = "command-args";
const SLASH_COMMAND_TAGS: &[&str] = &[COMMAND_NAME_TAG, "command-message", COMMAND_ARGS_TAG];
const SHELL_INPUT_TAGS: &[&str] = &["bash-input"];
const OUTPUT_TAGS: &[&str] = &[
    "local-command-stdout",
    "local-command-stderr",
    "bash-stdout",
    "bash-stderr",
];

/// How a user record starts that Claude Code's own commands and their output
/// leave. A reader that keeps only the newest prompts does not count these
/// toward them, or a few commands in a row would leave none.
pub const CLAUDE_COMMAND_OPENINGS: &[&str] = &[
    "<command-name>",
    "<bash-input>",
    "<local-command-stdout>",
    "<local-command-stderr>",
    "<bash-stdout>",
    "<bash-stderr>",
];

/// Commands Claude Code runs itself that still give the agent work, when the
/// person says what: it prompts the agent with a new goal at once.
const RUN_COMMANDS_THAT_ASK: &[&str] = &["/goal"];

/// Whether a reader was given the whole text of a record, or its start.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recorded {
    Whole,
    /// Perhaps cut short, so the last tag may not close.
    Cut,
}

/// The command `text` records, or None for any other text, including the
/// person's own text that only mentions one of these tags.
pub(crate) fn claude_local_command(text: &str, recorded: Recorded) -> Option<ClaudeLocalCommand> {
    if let Some(elements) = envelope(text, SLASH_COMMAND_TAGS, recorded) {
        let field = |tag: &str| {
            elements
                .iter()
                .find(|(name, _)| *name == tag)
                .map(|(_, body)| body.trim())
                .filter(|body| !body.is_empty())
        };
        let name = field(COMMAND_NAME_TAG)?;
        let args = field(COMMAND_ARGS_TAG);
        let line = args.map_or_else(|| name.to_string(), |args| format!("{name} {args}"));
        // Claude Code names a command it runs itself first, and one it
        // prompts the agent with after its message.
        let ran = elements[0].0 == COMMAND_NAME_TAG;
        let asks = !ran || (args.is_some() && RUN_COMMANDS_THAT_ASK.contains(&name));
        return Some(if asks {
            ClaudeLocalCommand::Asked(line)
        } else {
            ClaudeLocalCommand::Ran(line)
        });
    }
    if let Some([(_, command)]) = envelope(text, SHELL_INPUT_TAGS, recorded).as_deref() {
        return Some(ClaudeLocalCommand::Ran(format!("! {}", command.trim())));
    }
    envelope(text, OUTPUT_TAGS, recorded).map(|_| ClaudeLocalCommand::Output)
}

/// `text` as `<tag>…</tag>` elements with nothing but whitespace around
/// them, each tag from `tags` and at most once.
fn envelope<'a>(
    text: &'a str,
    tags: &[&'static str],
    recorded: Recorded,
) -> Option<Vec<(&'static str, &'a str)>> {
    let mut rest = text.trim_start();
    let mut elements: Vec<(&'static str, &'a str)> = Vec::new();
    while !rest.is_empty() {
        let (tag, after_open) = tags.iter().find_map(|tag| {
            rest.strip_prefix('<')
                .and_then(|after| after.strip_prefix(*tag))
                .and_then(|after| after.strip_prefix('>'))
                .map(|after| (*tag, after))
        })?;
        if elements.iter().any(|(seen, _)| *seen == tag) {
            return None;
        }
        let close = format!("</{tag}>");
        match after_open.split_once(&close) {
            Some((body, after)) => {
                elements.push((tag, body));
                rest = after.trim_start();
            }
            None if recorded == Recorded::Cut => {
                elements.push((tag, after_open));
                rest = "";
            }
            None => return None,
        }
    }
    (!elements.is_empty()).then_some(elements)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ClaudeLocalCommand::{Asked, Output, Ran};

    /// The records Claude Code 2.1.346 writes: `ran` for a command it runs
    /// itself, `asked` for one it prompts the agent with.
    fn ran(name: &str, args: &str) -> String {
        format!(
            "<command-name>/{name}</command-name>\n            <command-message>{name}</command-message>\n            <command-args>{args}</command-args>"
        )
    }

    fn asked(name: &str, args: &str) -> String {
        format!(
            "<command-message>{name}</command-message>\n<command-name>/{name}</command-name>\n<command-args>{args}</command-args>"
        )
    }

    #[test]
    fn a_command_that_gives_the_agent_work_is_told_from_one_claude_code_runs() {
        for (text, command) in [
            (ran("compact", ""), Ran("/compact".into())),
            (ran("effort", "max"), Ran("/effort max".into())),
            (ran("plan", "Add touch"), Ran("/plan Add touch".into())),
            (ran("goal", ""), Ran("/goal".into())),
            (ran("goal", "Finish it"), Asked("/goal Finish it".into())),
            (asked("ship", "2.4"), Asked("/ship 2.4".into())),
            (asked("ship", ""), Asked("/ship".into())),
            (
                "<bash-input>git status</bash-input>".into(),
                Ran("! git status".into()),
            ),
            (
                "<bash-stdout> M a</bash-stdout><bash-stderr></bash-stderr>".into(),
                Output,
            ),
        ] {
            assert_eq!(
                claude_local_command(&text, Recorded::Whole),
                Some(command),
                "{text}"
            );
        }
    }

    #[test]
    fn only_a_text_cut_short_may_leave_its_last_tag_open() {
        let long = asked("ship", &"every step ".repeat(500));
        for (cut, starts) in [
            (&long[..4096], "/ship every step"),
            (&ran("goal", "Finish it")[..], "/goal Finish it"),
        ] {
            let Some(Asked(line)) = claude_local_command(cut, Recorded::Cut) else {
                panic!("a command that asks: {cut}");
            };
            assert!(line.starts_with(starts), "{line}");
        }
        let output = "<local-command-stdout>1\n2";
        assert_eq!(claude_local_command(output, Recorded::Cut), Some(Output));
        assert_eq!(claude_local_command(output, Recorded::Whole), None);
        for text in [
            "<bash-stdout>pasted</bash-stdout> what does this mean?",
            "why is <command-name>/loop</command-name> here?",
        ] {
            assert_eq!(claude_local_command(text, Recorded::Cut), None, "{text}");
        }
    }

    #[test]
    fn the_openings_are_those_of_what_claude_code_runs_and_prints() {
        for text in [ran("compact", ""), "<bash-input>ls</bash-input>".into()]
            .into_iter()
            .chain(OUTPUT_TAGS.iter().map(|tag| format!("<{tag}></{tag}>")))
        {
            let counted = !CLAUDE_COMMAND_OPENINGS
                .iter()
                .any(|opening| text.starts_with(opening));
            assert!(!counted, "{text}");
        }
        assert!(
            !CLAUDE_COMMAND_OPENINGS
                .iter()
                .any(|opening| asked("ship", "").starts_with(opening))
        );
    }
}
