//! GitHub CODEOWNERS patterns. Unlike gitignore, a later ownerless
//! match clears ownership. No negation, character classes or escaped #.
pub(super) struct Owners(Vec<(String, bool)>);

impl Owners {
    pub(super) fn parse(text: &str) -> Self {
        let mut rules: Vec<_> = text
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.starts_with(['#', '!']) || line.starts_with(r"\#") {
                    return None;
                }
                let end = line
                    .char_indices()
                    .find(|&(i, c)| c.is_whitespace() && !line[..i].ends_with('\\'))
                    .map_or(line.len(), |(i, _)| i);
                let pattern = &line[..end];
                if pattern.is_empty() || pattern.contains(['[', ']']) {
                    return None;
                }
                let mut owned = false;
                for owner in line[end..]
                    .split_whitespace()
                    .take_while(|s| !s.starts_with('#'))
                {
                    let (user, domain) = owner.split_once('@')?;
                    if domain.is_empty() || (!user.is_empty() && !domain.contains('.')) {
                        return None;
                    }
                    owned = true;
                }
                Some((pattern.replace(r"\ ", " "), owned))
            })
            .collect();
        if rules.iter().any(|(p, _)| p != "*") {
            rules.retain(|(p, _)| p != "*");
        }
        Self(rules)
    }

    pub(super) fn paths(self) -> Vec<String> {
        if self.0.last().is_some_and(|(p, owned)| p == "*" && *owned) {
            return vec!["all files (CODEOWNERS has only *)".into()];
        }
        if !self.0.iter().any(|(_, owned)| *owned) {
            return vec!["no files (CODEOWNERS assigns no owners)".into()];
        }
        self.0
            .into_iter()
            .map(|(p, owned)| if owned { p } else { format!("{p} (no owner)") })
            .collect()
    }

    pub(super) fn owns(&self, path: &str) -> bool {
        let parts: Vec<_> = path.split('/').collect();
        self.0
            .iter()
            .rev()
            .find(|(pattern, _)| matches_path(pattern, &parts))
            .is_some_and(|(_, owned)| *owned)
    }
}

fn matches_path(pattern: &str, path: &[&str]) -> bool {
    let directory = pattern.ends_with('/');
    let pattern = pattern.trim_end_matches('/');
    if !pattern.contains('/') {
        return path
            .iter()
            .take(path.len() - usize::from(directory))
            .any(|name| component(pattern, name));
    }
    let mut pattern = pattern.trim_start_matches('/').split('/').peekable();
    // Reachable offsets in the path. ** consumes zero or more components.
    let mut offsets = vec![false; path.len() + 1];
    offsets[0] = true;
    while let Some(part) = pattern.next() {
        if part == "**" {
            if pattern.peek().is_none() {
                return offsets[..path.len()].contains(&true);
            }
            for i in 0..path.len() {
                offsets[i + 1] |= offsets[i];
            }
        } else {
            for i in (0..path.len()).rev() {
                offsets[i + 1] = offsets[i] && component(part, path[i]);
            }
            offsets[0] = false;
            if pattern.peek().is_none()
                && (directory || part != "*")
                && offsets[..path.len()].contains(&true)
            {
                return true;
            }
        }
    }
    !directory && offsets[path.len()]
}

// Within one component only the last star needs to backtrack.
fn component(pattern: &str, name: &str) -> bool {
    let (mut p, mut n) = (pattern.chars(), name.chars());
    let mut star = None;
    loop {
        let next = p.next();
        if next == Some('*') {
            star = Some((p.clone(), n.clone()));
            continue;
        }
        let Some(c) = n.next() else {
            return next.is_none();
        };
        if next == Some('?') || next == Some(c) {
            continue;
        }
        let Some((rest, start)) = &mut star else {
            return false;
        };
        if start.next().is_none() {
            return false;
        }
        n = start.clone();
        p = rest.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_codeowners_examples() {
        for (rule, yes, no) in [
            ("*.js", "src/code.js", "src/code.ts"),
            ("*.txt", "nested/notes.txt", "notes.TXT"),
            (
                "/build/logs/",
                "build/logs/deep/error",
                "src/build/logs/error",
            ),
            (
                "docs/*",
                "docs/getting-started.md",
                "docs/build-app/troubleshooting.md",
            ),
            ("apps/", "src/apps/deep/main.rs", "src/apps"),
            ("/docs/", "docs/deep/file", "src/docs/file"),
            ("/docs/", "docs/file", "docs"),
            ("**/logs", "src/server/logs/error", "src/logstash"),
            ("a/**/b?.rs", "a/b1.rs", "a/b12.rs"),
            ("a/**/b?.rs", "a/x/y/b1.rs", "b1.rs"),
            ("a/**", "a/x/y", "a"),
            ("a/*/c", "a/b/c", "a/b/d/c"),
            (r"my\ files/", "my files/doc", "my/files/doc"),
        ] {
            let paths = Owners::parse(&format!("{rule} @org/team"));
            assert!(paths.owns(yes), "{rule} {yes}");
            assert!(!paths.owns(no), "{rule} {no}");
        }
    }

    #[test]
    fn last_match_can_remove_or_restore_ownership_and_the_blanket_is_just_a_fallback() {
        let rules = "# comment\n* @everyone\n/apps/ @team\n/apps/github # exception\n/apps/github/api/ team@example.org\n";
        let paths = Owners::parse(rules);
        assert!(paths.owns("apps/main"));
        assert!(!paths.owns("apps/github/readme"));
        assert!(paths.owns("apps/github/api/lib.rs"));
        assert!(!paths.owns("other"));
        assert!(Owners::parse("* @team").owns("any/path"));
        assert!(!Owners::parse("*.rs @team\n* @others").owns("other"));
        assert!(!Owners::parse("# empty\n!file @x\n[ab] @x\nnot-owner invalid").owns("not-owner"));
    }
}
