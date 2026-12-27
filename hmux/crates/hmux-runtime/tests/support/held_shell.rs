//! A shell program that runs until the test lets it go.

use std::path::Path;

/// A `/bin/sh` program that runs `first` and then stays until `hold` is gone:
/// a file the test removes, or its state folder, which goes with the test
/// whether it passes or panics. `first` reads `arguments` as `$1`, `$2`, ….
pub fn held_shell(hold: &Path, first: &str, arguments: &[&Path]) -> Vec<String> {
    let mut command = vec![
        "/bin/sh".into(),
        "-c".into(),
        format!("{first}\nwhile [ -e \"$0\" ]; do sleep 0.02; done"),
        hold.to_string_lossy().into_owned(),
    ];
    command.extend(
        arguments
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned()),
    );
    command
}
