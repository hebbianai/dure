//! Keep the raw log inside the desktop process for both execution hosts.
use crate::{shell_words, ssh};
use dure_source_control::{Budget, forge::Forge, push};
use std::path::Path;

#[tauri::command(async)]
pub(crate) fn git_push_warning(
    path: String,
    opts: Option<ssh::SshOptions>,
    mode: push::Push,
) -> Option<push::Warning> {
    let Some(host) = opts else {
        let root = Path::new(&path);
        return push::inspect(
            mode,
            |args, input, budget| push::local_git(root, args, input, budget),
            |args, budget| Forge::on_path().run(root, args, budget).ok(),
        );
    };
    let run = |command: String, input: Option<&str>, budget: Budget, partial: bool| {
        let limit = ssh::ExecBudget {
            timeout: budget
                .deadline()
                .checked_duration_since(std::time::Instant::now())?,
            output_limit: budget.output_limit(),
        };
        let result = ssh::exec_once_within(&host, &command, input, limit).ok()?;
        (result.code == 0 || (partial && result.code == 1)).then_some(result.stdout)
    };
    let directory = shell_words::quote(&path);
    push::inspect(
        mode,
        |args, input, budget| {
            let probe = if args.first() == Some(&"cat-file") {
                "GIT_NO_LAZY_FETCH=1 "
            } else {
                ""
            };
            let command = format!(
                "env LC_ALL=C GIT_TERMINAL_PROMPT=0 {probe}git -C {directory} --no-pager --no-optional-locks -c core.hooksPath=/dev/null -c core.fsmonitor=false -c core.askPass= {}",
                shell_words::join(args)
            );
            run(command, input, budget, args.contains(&"--dry-run"))
        },
        |args, budget| {
            run(
                format!(
                    "cd {directory} && env GH_PROMPT_DISABLED=1 gh {}",
                    shell_words::join(args)
                ),
                None,
                budget,
                false,
            )
        },
    )
}
