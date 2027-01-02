//! Dure commands whose silence is expected. Check the actual argument
//! boundaries: a tool may quote a command in its prompt or its output.

/// A CLI invocation that may explain a quiet foreground turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DureWait {
    Wait,
    Turn,
}

impl DureWait {
    /// A cheap filter before reading arguments. Paths can contain spaces.
    #[must_use]
    pub fn possible_launcher(name: &str) -> bool {
        let name = file_name(name.trim_matches(['(', ')', '[', ']']));
        // Linux reports the main thread name for recent runtime versions.
        // It only warrants a read. The executable in argv still has to match.
        is_node(name) || is_cli(name) || (cfg!(target_os = "linux") && name == "MainThread")
    }

    /// Recognize the CLI itself or its script as the runtime's entry point.
    #[must_use]
    pub fn from_argv(argv: &[String]) -> Option<Self> {
        let cli = match argv {
            [node, args @ ..] if is_node(file_name(node)) => args,
            args => args,
        };
        match cli {
            [program, command, ..] if is_cli(file_name(program)) => match command.as_str() {
                "wait" => Some(Self::Wait),
                "turn" => Some(Self::Turn),
                _ => None,
            },
            _ => None,
        }
    }

    /// A turn runs its command as a child as soon as the queue grants it.
    #[must_use]
    pub fn waiting(self, has_child: bool) -> bool {
        self == Self::Wait || !has_child
    }
}

fn file_name(path: &str) -> &str {
    std::path::Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
}

fn is_node(name: &str) -> bool {
    program_matches(name, &["node", "node.exe"])
}

fn is_cli(name: &str) -> bool {
    program_matches(
        name,
        &["dure", "dure.mjs", "dure.exe", "hebbian-ade", "hebbian-ide"],
    )
}

fn program_matches(name: &str, programs: &[&str]) -> bool {
    programs.iter().any(|program| {
        if cfg!(windows) {
            name.eq_ignore_ascii_case(program)
        } else {
            name == *program
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_invoked_command_explains_a_quiet_turn() {
        let classify = |args: &[&str]| {
            DureWait::from_argv(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(
            classify(&["/bin/dure", "wait", "--children", "any"]),
            Some(DureWait::Wait)
        );
        assert_eq!(
            classify(&["/bin/node", "/a path/dure.mjs", "wait", "worker"]),
            Some(DureWait::Wait)
        );
        assert_eq!(classify(&["MainThread", "dure.mjs", "wait"]), None);
        assert_eq!(classify(&["sh", "-c", "dure wait worker"]), None);
        assert_eq!(classify(&["node", "build.mjs", "dure", "wait"]), None);
        assert_eq!(classify(&["dure", "turn", "build"]), Some(DureWait::Turn));
        assert!(DureWait::Wait.waiting(true));
        assert!(DureWait::Turn.waiting(false));
        assert!(!DureWait::Turn.waiting(true));
    }
}
