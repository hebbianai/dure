//! Codex's decisions about hooks in an account: whether one is approved, and
//! whether it is off. Codex ties a decision to the hook's file, its event and
//! its position there, and an approval to a hash of what the hook says.

use serde::Serialize;
use serde_json::Value;

/// The hooks of one settings file before a launch writes it, and after.
pub(super) struct Rewritten {
    /// What the keys of its decisions start with, and those of the home's file,
    /// which Dure writes into the account as well.
    prefix: String,
    homes_prefix: String,
    before: Value,
    after: Value,
}

impl Rewritten {
    pub(super) fn new(
        (homes_prefix, prefix): &(String, String),
        before: Option<&impl Serialize>,
        after: Option<&impl Serialize>,
    ) -> Self {
        Self {
            prefix: prefix.clone(),
            homes_prefix: homes_prefix.clone(),
            before: hooks_of(before),
            after: hooks_of(after),
        }
    }

    /// Whether the hook a decision was made about has gone to another position.
    /// Codex wouldn't take the approval for the hook that is there now, but it
    /// would no longer see the home's approval of that one.
    fn has_moved(&self, key: &str) -> bool {
        let position = key.strip_prefix(&self.prefix).and_then(Position::read);
        let Some((position, hook)) = position.and_then(|at| Some((at, at.hook(&self.before)?)))
        else {
            return false;
        };
        position.hook(&self.after) != Some(hook) && position.has_elsewhere(&self.after, hook)
    }
}

/// `<event>:<group>:<hook>`, as at the end of a decision's key.
#[derive(Clone, Copy)]
struct Position<'a> {
    event: &'a str,
    group: usize,
    hook: usize,
}

/// A hook with the matcher it is for.
type Hook<'a> = (Option<&'a Value>, &'a Value);

impl<'a> Position<'a> {
    fn read(text: &'a str) -> Option<Self> {
        let mut parts = text.rsplitn(3, ':');
        let hook = parts.next()?.parse().ok()?;
        let group = parts.next()?.parse().ok()?;
        let event = parts.next()?;
        Some(Self { event, group, hook })
    }

    fn groups<'b>(&self, hooks: &'b Value) -> &'b [Value] {
        let mut events = hooks.as_object().into_iter().flatten();
        let event = events.find(|(name, _)| in_a_key(name) == self.event);
        event
            .and_then(|(_, groups)| groups.as_array())
            .map_or(&[], Vec::as_slice)
    }

    fn hook<'b>(&self, hooks: &'b Value) -> Option<Hook<'b>> {
        let group = self.groups(hooks).get(self.group)?;
        Some((group.get("matcher"), group.get("hooks")?.get(self.hook)?))
    }

    fn has_elsewhere(&self, hooks: &Value, hook: Hook<'_>) -> bool {
        self.groups(hooks).iter().any(|group| {
            let mut hooks = group["hooks"].as_array().into_iter().flatten();
            group.get("matcher") == hook.0 && hooks.any(|it| it == hook.1)
        })
    }
}

/// An event's name as a decision's key has it: `PreToolUse` is `pre_tool_use`.
fn in_a_key(event: &str) -> String {
    let mut key = String::new();
    for letter in event.chars() {
        if letter.is_ascii_uppercase() && !key.is_empty() {
            key.push('_');
        }
        key.push(letter.to_ascii_lowercase());
    }
    key
}

fn hooks_of(file: Option<&impl Serialize>) -> Value {
    let file = file.and_then(|file| serde_json::to_value(file).ok());
    file.map_or(Value::Null, |mut file| file["hooks"].take())
}

/// The decisions a person made in the account, out of all in its file. The home's
/// count for the rest: one that was only copied from there, and one about a hook
/// that stands elsewhere now. Codex asks about that again, as Dure approves
/// nothing for a person.
pub(super) fn made_in_the_account(decisions: &toml::Table, files: &[Rewritten]) -> toml::Table {
    let is_own = |key: &str, decision: &toml::Value| {
        files.iter().all(|file| {
            let copied = key.strip_prefix(&file.prefix).is_some_and(|position| {
                let homes = decisions.get(&format!("{}{position}", file.homes_prefix));
                homes == Some(decision)
            });
            !copied && !key.starts_with(&file.homes_prefix) && !file.has_moved(key)
        })
    };
    let decisions = decisions.iter();
    decisions
        .filter(|(key, decision)| is_own(key, decision))
        .map(|(key, decision)| (key.clone(), decision.clone()))
        .collect()
}
