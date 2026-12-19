//! Codex's decisions about the hooks of an account: whether one is approved,
//! and whether it is off. Codex ties a decision to the hook's file, its event
//! and its position there, and an approval to a hash of what the hook says.

use super::own_settings::{Document, as_text};
use serde_json::Value;

/// What one settings file says of hooks, before this launch writes it and
/// after. None when it can't be read, so nothing is known to have changed.
pub(super) struct Rewritten<'a> {
    /// What the keys of its decisions start with, and those of the home's file,
    /// which Dure writes into the account as well.
    prefix: &'a str,
    homes_prefix: &'a str,
    hooks: Option<[Value; 2]>,
}

/// Where the hook of a decision is now.
enum Now {
    InPlace,
    At(String),
    Gone,
}

impl<'a> Rewritten<'a> {
    pub(super) fn new<D: Document>(
        (homes_prefix, prefix): &'a (String, String),
        contents: Option<[&[u8]; 2]>,
    ) -> Self {
        let hooks = |content| {
            let mut file = serde_json::to_value(D::read(as_text(content)?)?).ok()?;
            Some(file.get_mut("hooks").map_or(Value::Null, Value::take))
        };
        let both = contents.and_then(|[before, after]| Some([hooks(before)?, hooks(after)?]));
        Self {
            prefix,
            homes_prefix,
            hooks: both,
        }
    }

    fn now(&self, position: Position) -> Now {
        let Some([before, after]) = &self.hooks else {
            return Now::InPlace;
        };
        let (was, is) = (position.hook(before), position.hook(after));
        if was == is {
            return Now::InPlace;
        }
        // One about no hook is left from one that was deleted.
        let Some(was) = was else {
            return Now::Gone;
        };
        if let Some(position) = position.of(was, after) {
            return Now::At(position);
        }
        match is {
            Some(is) if position.of(is, before).is_none() => Now::InPlace,
            _ => Now::Gone,
        }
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

    /// The hooks of the event with their places.
    fn hooks<'b>(&self, hooks: &'b Value) -> impl Iterator<Item = (usize, usize, Hook<'b>)> {
        let mut events = hooks.as_object().into_iter().flatten();
        let event = events.find(|(name, _)| in_a_key(name) == self.event);
        let groups = event.and_then(|(_, groups)| groups.as_array());
        let groups = groups.into_iter().flatten().enumerate();
        groups.flat_map(|(at, group)| {
            let hooks = group.get("hooks").and_then(Value::as_array);
            let hooks = hooks.into_iter().flatten().enumerate();
            hooks.map(move |(hook, says)| (at, hook, (group.get("matcher"), says)))
        })
    }

    fn hook<'b>(&self, hooks: &'b Value) -> Option<Hook<'b>> {
        let mut all = self.hooks(hooks);
        all.find_map(|(group, at, hook)| ((group, at) == (self.group, self.hook)).then_some(hook))
    }

    /// The position of `hook` in `hooks`, if it is there.
    fn of(&self, hook: Hook<'_>, hooks: &Value) -> Option<String> {
        let mut all = self.hooks(hooks);
        let (group, at, _) = all.find(|(_, _, it)| *it == hook)?;
        Some(format!("{}:{group}:{at}", self.event))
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

/// The decisions a person made in the account, out of all in its file. The
/// home's count for the rest, also for those that were only copied from there.
/// One about a hook that moved goes, and Codex asks again, as Dure approves
/// nothing for a person. That a hook is off goes along with it.
pub(super) fn made_in_the_account(decisions: &toml::Table, files: &[Rewritten]) -> toml::Table {
    let (mut own, mut moved) = (toml::Table::new(), toml::Table::new());
    for (key, decision) in decisions {
        if files.iter().any(|file| key.starts_with(file.homes_prefix)) {
            continue;
        }
        let mut files = files.iter();
        let of = files.find_map(|file| Some((file, key.strip_prefix(file.prefix)?)));
        let Some((file, position)) = of else {
            own.insert(key.clone(), decision.clone());
            continue;
        };
        let homes = decisions.get(&format!("{}{position}", file.homes_prefix));
        if homes == Some(decision) {
            continue;
        }
        match Position::read(position).map_or(Now::InPlace, |it| file.now(it)) {
            Now::InPlace => {
                own.insert(key.clone(), decision.clone());
            }
            Now::At(position) if is_off(decision) => {
                let off = toml::Table::from_iter([("enabled".into(), false.into())]);
                moved.insert(format!("{}{position}", file.prefix), off.into());
            }
            Now::At(_) | Now::Gone => {}
        }
    }
    own.extend(moved);
    own
}

fn is_off(decision: &toml::Value) -> bool {
    decision.get("enabled").and_then(toml::Value::as_bool) == Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// What is left of decisions about Stop hooks when a file that had the
    /// hooks `before` has `after`. One is its position and what it says.
    fn left(before: &[&str], after: &[&str], decisions: &[(&str, &str)]) -> Vec<(String, String)> {
        let file = |commands: &[&str]| {
            let groups = commands
                .iter()
                .map(|it| json!({"hooks": [{"command": it}]}));
            json!({"hooks": {"Stop": groups.collect::<Vec<_>>()}}).to_string()
        };
        let (before, after) = (file(before), file(after));
        let prefixes = (
            "/home/hooks.json:".to_string(),
            "/own/hooks.json:".to_string(),
        );
        let contents = Some([before.as_bytes(), after.as_bytes()]);
        let decisions = decisions.iter().map(|(key, decision)| {
            let decision = format!("{{ {decision} }}");
            let decision: toml::Table = toml::from_str(&format!("it = {decision}")).unwrap();
            (key.to_string(), decision["it"].clone())
        });
        let files = [Rewritten::new::<Value>(&prefixes, contents)];
        let left = made_in_the_account(&decisions.collect(), &files);
        let left = left.into_iter().map(|(key, it)| (key, it.to_string()));
        left.collect()
    }

    const FIRST: &str = "/own/hooks.json:stop:0:0";
    const SECOND: &str = "/own/hooks.json:stop:1:0";
    const THIRD: &str = "/own/hooks.json:stop:2:0";
    const YES: &str = "trusted_hash = \"sha256:a\"";
    const OFF: &str = "enabled = false";

    #[test]
    fn a_decision_never_lands_on_another_hook() {
        let off = |key: &str| vec![(key.to_string(), format!("{{ {OFF} }}"))];
        let yes = |key: &str| vec![(key.to_string(), format!("{{ {YES} }}"))];
        for (before, after, key, decision, expected) in [
            // In place, and edited there.
            (&["a", "b"][..], &["a", "b"][..], SECOND, YES, yes(SECOND)),
            (&["a"], &["edited"], FIRST, OFF, off(FIRST)),
            // Moved: Codex asks again, and what was off stays off.
            (&["a", "b"], &["new", "a", "b"], SECOND, YES, vec![]),
            (&["a", "b"], &["new", "a", "b"], SECOND, OFF, off(THIRD)),
            (&["a", "b"], &["b", "a"], FIRST, OFF, off(SECOND)),
            // Gone, with another one in its place, with none, and later.
            (&["a", "b"], &["b"], FIRST, OFF, vec![]),
            (&["a", "own"], &["a"], SECOND, OFF, vec![]),
            (&["a"], &["a", "new"], SECOND, OFF, vec![]),
            (&["a"], &["a"], SECOND, OFF, off(SECOND)),
        ] {
            let found = left(before, after, &[(key, decision)]);
            assert_eq!(found, expected, "{before:?} {after:?} {key} {decision}");
        }
        let both = [(FIRST, OFF), (SECOND, YES)];
        assert_eq!(left(&["a", "b"], &["b", "a"], &both), off(SECOND));
        let moved = format!("{OFF}, {YES}");
        assert_eq!(left(&["a"], &["b", "a"], &[(FIRST, &moved)]), off(SECOND));
    }

    #[test]
    fn a_copied_decision_is_the_homes() {
        let homes = "/home/hooks.json:stop:0:0";
        assert!(left(&["a"], &["a"], &[(homes, YES), (FIRST, YES)]).is_empty());
        let found = left(&["a"], &["a"], &[(homes, YES), (FIRST, OFF)]);
        assert_eq!(found, [(FIRST.to_string(), format!("{{ {OFF} }}"))]);
    }

    #[test]
    fn a_decision_dure_cannot_place_stays() {
        for key in [
            "/project/hooks.json:stop:0:0",
            "/own/hooks.json:later",
            "plugin",
        ] {
            assert_eq!(left(&["a"], &["b", "a"], &[(key, YES)]).len(), 1, "{key}");
        }
        let prefixes = (
            "/home/hooks.json:".to_string(),
            "/own/hooks.json:".to_string(),
        );
        let after = br#"{"hooks":{"Stop":[{"hooks":[{"command":"b"}]}]}}"#;
        let decisions = toml::Table::from_iter([(FIRST.to_string(), toml::Table::new().into())]);
        for contents in [None, Some([&b"{"[..], after]), Some([after, b"{"])] {
            let files = [Rewritten::new::<Value>(&prefixes, contents)];
            assert_eq!(made_in_the_account(&decisions, &files), decisions);
        }
    }
}
