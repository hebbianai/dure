# Dure: storage

## Check disk space and reclaim finished worktrees

When a shared host runs low on space, see which project and worktree holds the
build output before anyone deletes anything:

```sh
dure storage                       # free space, then build output per worktree, largest first
dure storage --project app --all   # every worktree of one project, by its name or ID
dure storage reclaim               # list finished worktrees Dure created; removes nothing
dure storage reclaim --yes         # remove them; branches and commits are kept
```

Build output means a checkout's `target` folders (Cargo, Maven) up to five
folders deep, outside `node_modules`, `.git` and nested worktrees. A worktree
Dure created for a Run is reclaimable when no session uses it, it is clean, Git
has not locked it, and its commits are on a branch; `merged` marks one whose
branch is already on the default branch. `reclaim --yes` checks each worktree
again and removes it with `git worktree remove`; a worktree that changed in
between is kept and named. Worktrees Dure did not create are listed but never
removed. `--json` returns the backend's full answer.

Measuring reads every build-output folder, so on a large host give the command
up to 3 minutes. When the time runs out it shows what it measured and prints the
command that measures each remaining project alone; `--json` lists what is left
under `unmeasured`. `--project` takes a project's name or ID, or the first 6 or
more characters of an ID that `dure projects list` shows short.

When a volume holding registered projects runs low, or its free space falls
fast, the backend sends one Message per episode to the lead of each live Run
in those projects (the Agent or Session that started it), not to its workers.
Run `dure storage` when you receive it.
