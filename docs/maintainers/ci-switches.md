# CI switches

These parts of CI can be switched off at once, without a merge. Use them when
the part misbehaves: a revert would have to pass the same checks, and for the
first one it would wait in the very line it is meant to repair. They need write
access, and a maintainer decides.

## Linux queue runners

`QUEUE_RUNNERS=self` routes the public checks' Linux jobs, including their
reusable workflows, to a maintainer-owned Linux machine, except the
[app core tests](ci.md#app-core-tests), whose programs only run where the checkout
has the same path. The `runs-on`
expression permits only `merge_group` in `hebbianai/dure`, reserving the pool
for merge-queue entries. Every other value, including an absent variable, uses
GitHub-hosted Ubuntu 24.04. Pushes to `main`, pull requests, manual dispatches,
scheduled runs and workflow-run continuations always use hosted machines.
macOS and Windows keep their existing runners.

```sh
# Enable only after the runners and the lead's watchdog are healthy.
gh variable set QUEUE_RUNNERS --body self --repo hebbianai/dure
# Fall back to hosted machines.
gh variable set QUEUE_RUNNERS --body hosted --repo hebbianai/dure
```

The lead's Mac runs a launchd watchdog every minute. It reads the runner labels
from main's workflow and its local reusable workflows at the same commit.
After successful API reads show no online runner for a selected label for five
minutes, it checks the runner services over SSH. Only confirmed inactive services
trigger a switch to `hosted`. Failed API or SSH reads reset the offline timer
and leave health unknown. They never trigger a switch, cancellation or rerun.
Unused standby labels do not affect the decision. Every flip is logged.
Jobs already assigned to a queue label retain that selection. To move them,
the watchdog cancels affected trusted runs and reruns them with hosted routing.
It reruns a main push only if it is still the newest push run for that workflow.
An older push is cancelled without a rerun because the newer run covers it.
Each cancellation and rerun is logged and reported to the lead. It never cancels
pull request runs. Queue waits over 15 minutes on main's selected labels also
require switching to hosted. The watchdog reports older labels separately
until their jobs finish. A cancelled queue entry may need to be queued again.
The watchdog never enables the switch.

The runner service has a root-owned pre-job hook, outside the runner's writable
directory, that validates GitHub's event payload and runner-owned context before
checkout. It accepts only matching main pushes and main merge-group refs. The
installed runner's hook handler must exclude workflow-supplied environment
variables; verify this again when upgrading it. The repository requires approval
for all outside contributors' fork runs. An organization runner group restricted
to the main-ref workflow files provides a stronger access boundary; configuring
that requires an organization administrator's decision and credentials.

One runner service has 12 GiB and the label `dure-queue-large`, which no job
asks for since the app core tests stay hosted (#4359); two have 7 GiB each for general Linux jobs, and one has 3 GiB for
selected light jobs. One additional service remains stopped as standby. Every
active service is limited to three CPU cores, with no swap and `CARGO_BUILD_JOBS=3`. The 29 GiB combined memory cap
leaves headroom for the operating system. Each runs as a separate unprivileged
account, with sudo only to its paired unprivileged script-test account.
No job needs Docker. Node and pnpm follow the repository pins, and Rust
follows `rust-toolchain.toml`.
The machine is provisioned with the Tauri/WebKitGTK development packages,
build tools, zsh, Python, OpenSSH and the GitHub CLI before runners start.
Jobs do not install system packages. Cargo and package-manager downloads stay
in each account's home. Runner tool caches and Cargo build output persist
between trusted jobs, and so do the Ghostty proofs the Hmux tests build (in
`~/.cache/Dure/ghostty-vt`, one per recipe; nothing prunes older ones). The Rust cache action runs only on hosted machines
to protect the persistent runners' Cargo and Rustup binaries during cleanup.

The current route uses `dure-queue-v3` for general Linux jobs. The 3 GiB runner serves only
`dure-queue-light`; the two general runners also accept that label. Light
routing covers selection, documentation, store-step and aggregate checks,
dependency advisories, `scripts-slow`, and the four grouped script suites.
Their observed complete-job memory peaks were below 2 GiB. The main `scripts`
project reached about 4 GiB and stays on the general pool. The routing test
requires review before adding another light script variant.

The Mac-side capacity controller selects hosted machines when more than ten
self-hosted jobs wait, or the oldest wait exceeds eight minutes. Existing jobs
keep their selected labels and drain. Automatic return requires fewer than
five waiting jobs and an oldest wait below five minutes for ten continuous
minutes, plus healthy runners. Release jobs take priority: queued release jobs
block a move to hosted, and a hosted release job waiting over five minutes
while hosted merge-queue jobs are active triggers a return to healthy
self-hosted capacity. An unavailable API observation does not clear protection.

The installed root-owned hook is outside every checkout and is updated manually
only after the lead approves it. Runner auto-update
is disabled. The watchdog reports a new release to the lead for review before
an administrator installs it.

Run `pnpm exec vitest run scripts/ci-queue-runners.test.mjs` to check every
workflow's runner selection and the hook's payload validation. Keep registration
tokens short-lived, register from the administrator's computer, and never store
repository-administrator or personal tokens on the runner machine.

## The line for hosted macOS runners

Runs outside `main`, its merge queue and releases stand in one line for hosted
macOS runners and start one at a time, behind the merge queue; a run after the
merge waits by the same rule in a line of its own
([rule](ci.md#the-line-for-hosted-macos-runners),
[decision](../../scripts/lib/hosted-macos-line.mjs)). While the repository has
the label `ci: macos line off`, the rule before it applies: a run yields to a
release for 5 hours and to `main` and the merge queue for 90 minutes, counted
from when it asked, and to no other run. Merge queue entries then no longer let
a release go first.

```sh
# off
gh label create "ci: macos line off" --repo hebbianai/dure \
  --description "While this label exists, the line for hosted macOS runners is off (docs/maintainers/ci-switches.md)"
# on again
gh label delete "ci: macos line off" --repo hebbianai/dure --yes
```

**While a release runs, this can make the wait longer.** The rule before yields to
a release until that is finished. The line yields only until the release's builds
have their runners.

The run at the front reads it every two minutes, before anything else, so it also
works while GitHub answers only in part. When no release runs, the runs that asked
more than 90 minutes ago then go one after the other, each in about a minute. The others still give `main`
and the merge queue what is left of their 90 minutes. The label only has to exist;
it is not put on anything. A repository variable can't do this: its value is fixed
when a job starts, and a workflow's token may not read it again.

To see why runs wait, look for the job `Hosted macOS turn / Wait for its turn` that
is running, not pending. There is one at the front of each line: the ordinary one,
and a second one while more than 80 runs wait. Its log names the run it waits for
at every look.

## Pull requests giving way

Pull request runs plan in three lanes, one at a time in each, and give way while
a job of `main`, its merge queue or a release waits for a hosted Linux or Windows
machine ([rule](ci.md#pull-requests-give-way-to-merges-and-releases)). While the
repository variable `PULL_REQUESTS_GIVE_WAY` is `off`, pull request runs plan at
once again and don't give way.

```sh
# off
gh variable set PULL_REQUESTS_GIVE_WAY --body off --repo hebbianai/dure
# on again
gh variable delete PULL_REQUESTS_GIVE_WAY --repo hebbianai/dure
```

A job reads it when GitHub creates it, so it counts for runs that start after the
change. Runs already waiting in a lane keep their place; a run at the front of
one goes on at the latest 15 minutes after it started.

## Leaving macOS checks to the merge queue

Pull requests leave their macOS checks to the merge queue, and the Windows
installer to the nightly build, unless they have the label `ci: macos`
([rule](ci.md#macos-checks-on-a-pull-request)). A maintainer's pull request also
leaves its other Rust jobs to the queue. While the repository has the label
`ci: macos on every pull request`, every pull request runs all of them itself
again.

```sh
# off: every pull request runs its macOS checks itself
gh label create "ci: macos on every pull request" --repo hebbianai/dure \
  --description "While it exists, pull requests run their macOS checks themselves (docs/maintainers/ci-switches.md)"
# on again
gh label delete "ci: macos on every pull request" --repo hebbianai/dure --yes
```

Runs read it when they start, so it counts for the next push, or for a rerun of
all jobs. The merge queue runs the checks a change waits for, and `main` the others
after the merge, either way. If GitHub can't
be read, a pull request runs its macOS checks itself.

Go back to the old rule when real macOS failures take more than one in twenty
entries out of the queue within a week.

## Cancelling the runs of replaced merge queue entries

When GitHub rebuilds merge queue entries,
[merge-queue-cleanup.yml](../../.github/workflows/merge-queue-cleanup.yml) cancels
the runs of the old ones. If it ever cancels a run that is still needed, its pull
request leaves the queue with `failed checks`, although nothing failed.

```sh
# off
gh workflow disable merge-queue-cleanup.yml --repo hebbianai/dure
# on again
gh workflow enable merge-queue-cleanup.yml --repo hebbianai/dure
```

Nothing else depends on it. While it is off, old runs keep their runners until
they finish; `gh run cancel <run>` ends one by hand. The replaced copies of
`main`'s caches stay too, until GitHub needs the room.
