# How the public checks run

This page describes how the public workflow selects, orders and records its
checks. What a contributor runs, and what a pull request needs before it merges,
is in [Checks and review](../../CONTRIBUTING.md#checks-and-review).

## Which jobs a change selects

The workflow pins its action versions in
[public-repository.yml](../../.github/workflows/public-repository.yml). It runs for
pushes to `main`, pull requests targeting `main`, entries of `main`'s merge
queue, and manual dispatches.
Documentation-only changes run change classification and documentation checks;
code suites are skipped. Code, dependency and CI changes, uncertain comparisons,
and manual dispatches on a branch run the complete public checks, except that the Hmux job
runs only when Hmux, a crate it links, the terminal-state protocol, a file its tests
read or the one CLI command they run is affected,
the app core job only when the app core, a crate it links or a file its tests
read, such as a module of the `dure` CLI, is affected, the desktop job only when `src-tauri` or
a crate it links or tests against is affected, the relay job only when the
relay or the shared protocol it routes is affected, the shared-protocol job
only when that protocol, the hub client, the team scenarios or a crate they
build is affected, the phone Rust job only when the phone's native crate
(`mobile/src-tauri`), its lockfile, a crate or file it compiles in, or the
`hmux pair start` code its pairing tests run is affected, and the sampler job
only when the process sampler (`crates/hebbian-process-sampler`, with its agent
provider crate and the executable vector its tests read) is affected. The Hmux local
runtime modules the classifier lists, which the phone's build leaves out with
its features, do not select the phone Rust job. The desktop job also runs the
sampler's tests on macOS, so a change that selects the sampler job selects it
too. Shared inputs, CI changes, uncertain
comparisons and manual dispatches select all seven. Of these, the app core, Hmux and
desktop jobs run [before or after the merge](#what-runs-after-the-merge). A change that selects no job on a hosted macOS
runner, such as a frontend change, waits for none. The existing
[scope classifier](../../scripts/lib/push-gate-scope.mjs) owns path classification, and
a test holds it to each Rust job's `Cargo.lock`: when a job starts to link another
crate of this repository, give that crate's path the job's scope there.

On a pull request, the selected jobs that run on macOS wait for its merge queue
entry unless it has the label `ci: macos`, as
[macOS checks on a pull request](#macos-checks-on-a-pull-request) says.

A maintainer's pull request, from a branch of this repository and not opened by
Dependabot, runs only the quick checks: documentation, the store steps, types and
lint, and the frontend, script and mobile web suites. Its Rust jobs, on every
system, run on its merge queue entry and on `main`, and its run's summary says
so. The label `ci: macos` brings all of them back to the pull request. A fork's
pull request runs every job its change selects, because nobody else runs its
code before a maintainer queues it, and so does Dependabot's
([plan](../../scripts/public-ci.mjs)). The Dure lead decided this on 2026-12-21
(#2866): maintainers' pull request runs held about 29,600 hosted job-minutes that
day, and the merge queue's runs waited behind them for a machine.

## What runs after the merge

The app core, Hmux and desktop jobs take longer than every change should wait
(#2866). A pull request and its merge queue entry run such a job only for a change
to a file that the job's tests cover themselves: the part's own code, or a file
elsewhere that they start, read or compile in, such as a module of the `dure` CLI
(`suiteOwnsPath` in the [scope classifier](../../scripts/lib/push-gate-scope.mjs)). A
new version of Dure in a manifest or lockfile is no such change. For a change that
only reaches the part, through a crate it links or a shared file, the lints, types
and compile checks run before the merge and the job after it.

A merge queue entry also leaves out such a job when its pull request's own run
passed it on the same head in the last six hours. It runs the job again when the
change touches the part's own files on the ground where a later fix can't take a
mistake back: saved data and its steps, protocols between versions, sign-in and
accounts, remote access and keys, the updater, and starting and stopping sessions
(`onSensitiveGround` in the scope classifier). What two changes break only
together then shows in the run after the merge.

[after-merge.yml](../../.github/workflows/after-merge.yml) runs the three jobs on
`main`, for everything since its last successful run, whether or not the queue ran
them. One run goes on while a newer push replaces the one waiting behind it. Its
macOS jobs wait for hosted runners in a line of their own, by the
[same rule](#the-line-for-hosted-macos-runners), but not behind other runs in the
line. While they wait, the run watches itself. Once one of its own jobs has
failed, timed out or was cancelled, its macOS jobs don't run, so it reports at
once. To check that commit again, re-run all its jobs: a rerun of the failed jobs
alone leaves the macOS jobs skipped. After an hour, if a newer push's run waits
behind it, it is cancelled and reports nothing, and the newer run checks the same
commits. It keeps its place while no run here has passed for 3 hours, and a
dispatch or a rerun never gives way. Neither the queue nor a release waits for
it, and its result is no release evidence: a dispatch of `public-repository.yml`
on `main` or on a release's tag leaves these jobs
out as well. A release with `verification=full` runs their suites itself before it
makes its tag. A run that doesn't pass opens an issue, or adds a comment to the open
one, with the changes it covered. To run the three jobs without a new commit on
`main`, dispatch `after-merge.yml`. On any other branch a dispatch of
`public-repository.yml` runs every check, so a change to these jobs can run them first.

## App core tests

Compiling the control plane takes longer than its tests, so the app core job
compiles once and runs in parallel (#4359). `App core checks (build …)` builds the
test programs of one set, runs its doc tests and hands the programs on as an
artifact; `App core checks (<set> K/N)` runs every Nth test of the set
([script](../../scripts/app-core-tests.mjs)). A new test is in a slice without any
list to edit. When a slice gets slow, give its set one more in the job's matrix.
The checkout's path is compiled into the programs, so these jobs run on hosted
machines in the merge queue too.

The control plane library runs in two sets. Only whole modules in
[`workflow_tests.rs`](../../crates/dure-app/control-plane/src/workflow_tests.rs)
choose a build. The `service` set also runs every test shared by both builds,
including new modules without a feature. The 18 MiB check counts the larger
build, including all shared fixtures. Plain `cargo test` still builds both
sets in one program.

To run the workflow set locally, use

```sh
node scripts/app-core-tests.mjs build workflow
node scripts/app-core-tests.mjs run workflow 1/1
```

## The required result

The required `Public repository checks` result runs for every pull request, merge
queue entry, push and manual dispatch. It requires successful classification and documentation
checks, plus every selected frontend, script, mobile web, dependency advisory,
Linux lint, shared-protocol, phone Rust, Windows compile, sampler, Hmux, app core, desktop and relay check. A failed classification or an unexpectedly skipped, failed or
cancelled required job cannot pass this result. In the merge queue, a change that
does not compile, or fails the types or lints, ends its run as soon as those jobs
are done, so that it does not hold up the entries behind it; on a pull request the
other jobs go on, and its author sees everything that fails. A newer update to the same pull
request cancels its older run, and that cancelled run fails this result. A merge
queue entry checks its own change on top of `main` and the entries ahead of it,
and its run finishes unless it stops itself that way or GitHub replaces or removes the entry. Pushes to `main` share one queue: the running push run always finishes, and a newer
push replaces the push run waiting behind it, so push runs no longer overlap. A
rerun of an older push run queues on its own and replaces nothing. Pushes and
manual dispatches, including dispatches on a tag or another branch, check from
the newest earlier `main` commit that a successful push or dispatch run of this
workflow on `main` checked, so they also cover the range of any run that was
replaced; a failed or cancelled run never moves that starting point. From there
the starting point moves up through the commits the merge queue checked on top
of their parent. When that covers every pushed commit, the push run repeats no
code check, except the jobs whose Rust cache on `main` a dependency or toolchain
change left behind: only `main`'s runs save it. A commit that skipped the queue,
and everything above it, is checked by the push run. The lookup
reads the 100 newest successful push, dispatch and merge queue runs each and
searches the 500 first-parent commits before the run's commit. If it finds no
checked commit, or GitHub can't be read twice in a row, the run starts from the
oldest commit searched and runs every check that a change on `main` can wait for. Manual dispatches are never
cancelled. Mobile web, app core and relay
checks run on Linux, and the shared desktop/mobile protocol and the hub client
that speaks it are formatted, tested and linted on Linux, Windows and macOS. The
phone's native crate is formatted, tested and linted on Linux with the commands
of `pnpm verify:push:mobile-rust`, compiled for Android (`aarch64-linux-android`)
with `pnpm mobile-rust:android` there, and built and linked for iOS (`aarch64-apple-ios`)
with `pnpm mobile-rust:ios` on macOS, the only host with the iOS SDK its build
scripts and the link need. Each merge queue
entry runs both on the tree it puts on `main`, so two pull requests that pass on
their own can't combine into a phone that doesn't build. The desktop app
is compiled on a Windows runner with `pnpm app:windows:check`
(a `cargo check` of src-tauri) for every change the desktop
checks would test, on the pull request too: the desktop checks build that code
for macOS only. Empty files
stand in for the sidecars, which tauri-build copies and the check never runs.
Its part `private` runs beside that with `pnpm private:windows`: it tests what
keeps sign-in files (`dure-private-files`) and the backend's pipe
(`dure-backend-client`, `hmux-local-platform`) to one account there. These tests
make local accounts and a small drive, so run them only on a machine that is
thrown away.
The process sampler, which Hmux, the app core and the desktop app link without
its tests, is formatted, tested and linted on Linux and Windows with `pnpm sampler:verify`,
the commands of `pnpm verify:push:sampler`, on the pull request too. Its census
code differs on macOS, so the desktop checks also run `pnpm sampler:test` and
`pnpm sampler:clippy` there when the plan selects the sampler: a step of a job that takes a hosted Mac
anyway, instead of a job that would take another.
The job `Hmux tests on Linux` runs every Hmux crate's tests in three parts. The
`workspace` part runs the crates that neither link the Ghostty core nor start the
runtime (`pnpm hmux:test:workspace`). The two `ghostty` parts run the other four
(the runtime, the Host, the CLI and the core) as static `x86_64-unknown-linux-musl`
programs, linked with the core that Linux x86_64 prepares. They are cut by test
program: `hmux:test:ghostty:managed` runs the programs whose names start with
`m`, `hmux:test:ghostty:rest` the others, the unit tests, the doctests, the
Host's timing test alone and the unit tests of the proof's builder. The Hmux checks on macOS ARM64 run what only a Mac
checks (`pnpm hmux:verify:ci`): the tests of the modules whose code differs on
macOS, the broker's descriptor census among them, and the lints, which also
read that code. They also run the guardian's fault matrix, as main did. The
local `pnpm hmux:test` runs every crate's tests and the fault matrix. The desktop
checks run the desktop app's tests on macOS without either Hmux program:
tauri-build copies both into the app, so CI stands in for them with programs
that fail the job if a check runs one, and Hmux's own tests run the runtime.
They build only its unit tests: Cargo compiles the whole app once more for an
integration test, an example or the program, so a new desktop test belongs in
`src-tauri/src`. `Rust lints on Linux` compiles and lints everything else, for
Linux and for macOS, and `pnpm verify:push:desktop`, which the nightly full
verification runs, builds and links it on a Mac. The job builds the tests
(`desktop:verify:ci:compile`) before it runs them (`desktop:verify:ci`), and the run
has a 10-minute limit of its own, so a test that hangs fails in minutes.
CI builds the app's tests without debug info;
a failing test still names its file and line. For a backtrace with
line numbers in the app's own code, run the test on a Mac:
`pnpm hmux:runtime:stage:dev`, then
`RUST_BACKTRACE=1 cargo test --manifest-path src-tauri/Cargo.toml --package dure <test>`.
In CI, dispatch the workflow on a branch whose `desktop:verify:ci` and
`desktop:verify:ci:compile` drop `--config profile.test.debug=false`, and whose
`desktop:verify:ci` sets `RUST_BACKTRACE=1`, which no job sets. These jobs use hosted runners with read-only repository permissions; they do
not use publisher credentials or maintainer machines. Platform-native
desktop/mobile packaging and device acceptance remain separate checks.
Pull requests that change the Linux packaging path, or the fake provider its
smoke starts an agent from, also run the
[Linux package workflow](../../.github/workflows/linux-desktop.yml): it builds the
AppImage and Debian packages for x86_64 and arm64 and starts each AppImage under
a virtual display. It is not part of `Public repository checks`. It also
builds `main` every night, opening an issue when that fails: most changes that
can break the packages' smoke run none of it before a release.

## macOS checks on a pull request

A pull request runs no macOS checks unless it has the label `ci: macos`, or the
repository has the label `ci: macos on every pull request`
([switch](ci-switches.md#leaving-macos-checks-to-the-merge-queue)). Without
either, the Hmux and desktop jobs (with the desktop job's tests of the process
sampler) and the macOS parts of the shared-protocol and
phone Rust jobs run on its merge queue entry, on the commit the queue then puts on `main`, and
a fork's or Dependabot's pull request shows the check `macOS checks run in the merge queue`
([decision](../../scripts/lib/pull-request-macos-checks.mjs)). When its labels
can't be read, or the change can't be compared, it runs them. A manual dispatch on a branch,
`gh workflow run public-repository.yml --ref <branch>`, runs the complete checks
on that branch.

The label and the dispatch both wait for a free Mac behind the merge queue. In
these checks the label decides only where the selected macOS checks run; a
change that selects none still runs none there. It also builds the Windows
installer on the pull request (below). Every other event runs the macOS checks its
change waits for, and only those runs count as evidence for a commit of `main`.
Maintainers can [switch this
off](ci-switches.md) without a merge.

## Backend tests on Windows

[backend-on-windows.yml](../../.github/workflows/backend-on-windows.yml) runs, on
Windows every night, the tests of the control plane, of the crates that start
providers and keep their accounts, and of the contracts they share (`dure-app`):
on four machines for about half an hour each. A change waits for none of them; a
red night opens an issue. To check a branch, dispatch the workflow on it. On a
Windows computer the same tests are `pnpm app:windows:test --lib --bins` and
`pnpm app:windows:test --cargo-profile dev --test *`. A test that can't pass on
Windows yet is ignored there with its reason:
`#[cfg_attr(windows, ignore = "… yet (#1954)")]`.

## The Windows installer

The [Windows installer workflow](../../.github/workflows/windows-desktop.yml) builds
the installer and runs the Rust tests and lint of
the desktop app on Windows, the same two commands as in
`pnpm app:windows:verify`, which no other check runs. On another Windows machine
[a smoke](../../scripts/qa/windows-desktop-smoke.mjs) then goes a person's way:
it installs the app without choices, opens a terminal, closes the app, installs
it again, finds that terminal still running, and uninstalls the app with
terminals open, first cancelling at the warning about them. Nothing is left
behind but the person's data.
[The installer's hooks](../../src-tauri/windows/installer-hooks.nsh) make those
last two work. [Another smoke](../../scripts/qa/windows-update-smoke.mjs)
installs the last nightly build and updates it to the new one from the app, with
a terminal open; uninstalling then leaves nothing of either version, only the
person's own files. It answers the update feed's address on its own machine and never
reads the public feed. The kept build's own updater does the work, so a change
that breaks the updater shows one night later. The workflow is not part of
`Public repository checks`, and the merge queue does not run it. It
builds `main` every night, opening an issue when that fails. It builds a pull
request, except Dependabot's ([below](#dependabot-pull-requests)), only when a
label on it or on the repository asks for its macOS checks
([above](#macos-checks-on-a-pull-request)) or its labels can't be read, because
its inputs take a hosted macOS runner for 17 minutes that the merge queue would
otherwise wait for. For a change to Windows code, set the label before the push or start it on
the branch: `gh workflow run windows-desktop.yml --ref <branch>`. From a fork,
ask for it in a comment: a maintainer sets the label `ci: macos`, then reruns
all jobs of the pull request's `Windows desktop installer` run. Without the
label, a change to the desktop's code still gets the Windows checks
([above](#the-required-result)); the installer workflow adds the packaging, the
smoke, and those tests and lint.

[Windows release build](../../.github/workflows/windows-release.yml) runs the same
build and smokes for every release once its Release run has succeeded, from the
release's own commit. The release doesn't wait for it, and it takes no Mac: the
programs for SSH hosts come from the release's Linux supply, and the terminal core
proof from the newest nightly Windows build with the same recipe. The app lists
those programs and downloads them from the release, as on macOS and Linux; a
nightly build has no list, so it can't set up a terminal on a new host. It publishes
nothing; its installer is unsigned and kept for 3 days. A failure opens an issue.
A release run that made a draft of a branch, which is never published, gets no
build.
If the recipe changed since the last night, the run fails; start it again after
the next one with `gh workflow run windows-release.yml -f tag=vX.Y.Z`. It also
fails for a release without Linux packages (`DURE_RELEASE_LINUX` off).

Signing is prepared and off. The job `sign` takes the tested installer, has
Microsoft's Azure Artifact Signing sign every program in it and the installer
itself, and checks each signature. Only Node.js keeps its maker's signature, by
that maker's exact name and as the file that was tested. The check finds programs by their content, and
refuses an archive, because Windows judges what is unpacked from it too. The job
uploads the result for 3 days and publishes nothing. The signed installer is then
installed, used, uninstalled and updated to like the unsigned one. Before the repository
variable `WINDOWS_SIGNING` is set to `on`, a maintainer creates, in this order:

1. in this repository, the environment `windows-release`, as `macos-release` is set
   up: open to `main` only, with a required reviewer and without administrator
   bypass. It comes first, and stays as long as the next step's credential exists:
   GitHub makes a missing environment by itself, without any protection, and then
   anybody who can push a branch could sign;
2. in Azure, a signing account with a public trust certificate profile, and an app
   registration without a password. Its role is `Artifact Signing Certificate
   Profile Signer` on that profile only. Its federated credential has the subject
   `repo:hebbianai@212116736/dure@1316923296:environment:windows-release`;
3. in the environment, the variables `AZURE_SIGNING_ENDPOINT`,
   `AZURE_SIGNING_ACCOUNT`, `AZURE_SIGNING_PROFILE`, `AZURE_CLIENT_ID` and
   `AZURE_TENANT_ID`. None of them is a secret.

Approve a signing within 3 days: the installer is gone after that, and the Windows
builds of later releases wait until then. A release from before the signing scripts
can't be signed: the job says so.

## Dependency advisories

The `Dependency advisories` check audits the shipped Cargo and npm lockfiles. A
new advisory against one of their dependencies fails it on every code pull
request, so on a pull request that changes nothing the failed audits read, its
summary says that the failure comes from `main`.
[The same audit](../../.github/workflows/dependency-advisories-of-main.yml) runs on
`main` every night and opens an issue while it fails.

## Store steps

The `Store steps` check compares each store's list of steps
(`store-steps.sql`, see [store changes](../../CONTRIBUTING.md#store-changes))
with the list on the commit the plan compared against: on a pull request the
`main` it merges into, in the merge queue the entry ahead of it. It refuses a
change to a step that is on that commit and a new step that is not numbered
next, and its log names the next free number. Of two queued changes that took
one number, Git can't merge the second, since both end the list; the check
names the number when that pull request runs again on main. Its summary says
for each new step whether it is `additive` or `needs the lead`, and why; that
verdict never fails the check.

## The line for hosted macOS runners

Hosted macOS runners are the account's scarcest runners, and main and release
work gets them first: the Release workflow on `main`, and the public checks on
`main`, on an entry of its merge queue or on a release tag. Every other run with
a job on a hosted macOS runner (the macOS supply of the Windows installer, a
dispatch on another branch such as the checks the
Dependabot jobs start, a control-plane build for macOS QA, and a pull request
that runs its macOS checks itself, such as one with the label `ci: macos`)
first waits for its [hosted macOS turn](../../.github/workflows/hosted-macos-turn.yml). These runs stand in one line,
oldest first. Only the run at the front uses a runner to wait, because the
number of jobs the account may run at once is limited. It starts its macOS jobs
when no release still has to get the runners for its builds, when neither `main`
nor its merge queue has a hosted macOS job waiting for a runner, and when the
run that had its turn before has its runners. So at most one run's jobs stand in
front of the merge queue's, and one run's [after the merge](#what-runs-after-the-merge),
which waits by the same rule in a line of its own.

A new version goes out as soon as it is built, so the release comes first. An
entry of the merge queue starts its hosted macOS jobs at once, unless a hosted
macOS job of the release waits for a runner, or the release is about to queue its
builds and none of its jobs holds such a runner. The entry then waits, for at
most 30 minutes, so that the build finds a free runner. It doesn't wait while
the release's verification runs on a Mac or its build waits for an approval.
Entries of the queue don't wait for each other or for anything else. If GitHub
can't be read, the entry doesn't wait.

The wait can delay checks but never skips or fails them. It ends when neither
`main` nor the merge queue has moved for 90 minutes and the run before has
waited for a runner as long, when GitHub can't be read and the run has waited
that long in all, or after 5 hours at the front; its step summary says what the
run waited for. Maintainers can [switch this line
off](ci-switches.md) without a merge. Rerunning only failed
jobs does not ask for a new turn, so rerun hosted macOS jobs only while no
release, `main` or merge queue job waits for such a runner.

## Pull requests give way to merges and releases

The account runs only so many hosted jobs at once, and GitHub gives a free
machine to the job that has waited longest. So when the machines are full, jobs
that came first stand in front of `main`'s, its merge queue's and the release's.
Pull request runs, and dispatches of the public checks on a branch, therefore
stand in one line of their own before they start: they plan one at a time, and
the others wait in the plan job's concurrency group, without a machine. The run
at the front gives way while any job, whoever's it is, has waited a minute or
more for a hosted Linux or Windows machine, but not a job stuck for over an hour;
the Macs have [their own line](#the-line-for-hosted-macos-runners). The line has
100 places, and GitHub cancels every run beyond them. It goes on once no job waits that long,
after 15 minutes at the front at the latest, or at once when GitHub can't be
read, and it never fails the run. Its step summary names what it gave way to
([script](../../scripts/pull-request-turn.mjs)). `main`, its merge queue, the
release and a dispatch on `main` or a release tag never stand in this line. So
only the jobs of the last run or two are in front of them. A pull request's run of
the Linux package workflow gives way the same way before it builds, in a job of
its own outside the line.

A branch that replaces a workflow with jobs of its own and dispatches it goes
around this line. Such a run gives way when its jobs need a first job like
`give-way` in [linux-desktop.yml](../../.github/workflows/linux-desktop.yml).

On a calm day the line costs a run about half a minute. When the machines are
full, a run also waits behind the others in the line. That is the point: these
runs give way. A newer push to the pull request cancels the waiting run, and the
new one joins at the back. Maintainers can [switch it
off](ci-switches.md#pull-requests-giving-way) without a merge.

To see how long `main` waits, compare each job's `created_at` and `started_at` in
`gh api repos/hebbianai/dure/actions/runs/<run>/jobs`.

## A control-plane build for macOS QA

Native QA of a branch on a Mac needs that branch's `dure-control-plane` built
for macOS. When the Mac has no room to build it,
[a hosted Mac builds it](../../.github/workflows/control-plane-macos-artifact.yml).
Dispatch it on the branch, with the full SHA of the branch's head:

```sh
gh workflow run control-plane-macos-artifact.yml --ref <branch> -f sha=<full SHA>
gh run download <run id> -n dure-control-plane-macos-<full SHA>
chmod +x dure-control-plane
```

The branch must include this workflow, so merge `main` into it first. The SHA
must be all 40 characters and the commit the run was dispatched at. A branch
name, a tag, a short SHA or any other commit is refused before the build.
Building on the branch keeps it in the branch's cache scope. The commit's
build scripts run with the job's Actions token, so this way they can reach
only that branch's caches, never `main`'s. The run waits for its hosted macOS
turn like other runs that aren't main or release work. It reads no secret,
restores and saves no cache itself, and keeps the debug binary, for Apple
silicon Macs only, for one day.

## The label for urgent fixes

The label `ci: urgent` marks a fix that a release or the team waits for. **Only
a maintainer sets it.** Write access is enough to set a label, so this is a
rule, not a permission: contributors and agents who work on a pull request ask
for it and don't set it themselves. The label changes nothing in CI by itself:
the pull request's checks run, and wait for a [hosted macOS
turn](#the-line-for-hosted-macos-runners), like those of any other.

A maintainer puts an urgent fix next in line in the merge queue, or any other
pull request that can't wait:

```sh
node scripts/enqueue-pull-request.mjs <number> --next
```

It goes in front of the entries that wait and behind those being checked, so its
own checks start when the first of these is done, less than half an hour later as
a rule. Place several one after another; the last one then stands first.

**Don't let it jump to the front of the queue.** GitHub then starts the checks of
every entry again that was being checked. Taking out an entry that is being
checked does the same to those behind it, so do it only when that entry must not
reach `main`. A release is made from a commit on `main`, so nothing has to be
held back for one.

## Dependabot pull requests

Dependabot pull requests skip the Windows desktop installer when they open or
update, so a batch of dependency bumps does not crowd those runners during the
day. Each night the
[Dependabot Windows installer batch](../../.github/workflows/dependabot-windows-batch.yml)
starts it once on the branch of every open Dependabot pull request that touches
its paths and has no build of its head yet, and the result shows on the pull
request. To get it sooner, run
`gh workflow run windows-desktop.yml --ref <dependabot-branch>`. Merge a
Dependabot pull request whose installer run was skipped only after that build
passes.

## Cancelled and rebuilt runs

Every workflow that pull requests run keeps one run in flight per pull request:
a newer update cancels the older run. Merging or closing the pull request also
starts a run of the three that can wait for their turn before they take hosted
runners (public repository checks, Windows and Linux desktop): it runs no job and
only cancels the run still going, which GitHub would leave going and waiting. Runs for pushes,
dispatches, releases and schedules are never cancelled by a newer run. When an
entry of the merge queue fails, or `main` moves outside the queue, GitHub rebuilds
the entries behind it with new runs; the
[merge queue cleanup](../../.github/workflows/merge-queue-cleanup.yml) then cancels the
old ones, which nothing waits for. A run whose entry was replaced before its
plan job started stops in that job, before its other jobs take machines: the
cleanup waits for a machine like any other job. It also removes the copies of `main`'s caches
that a newer copy of the same cache replaced, so that they don't push the ones in
use out of GitHub's room for a repository's caches. It has a
[switch](ci-switches.md) as well.

## Pushes to `main`

Repository roles `maintain` and `admin` can push directly to `main` and merge
without the queue or the required CI result. This exception covers the pull-request
and status-check requirements; force-push, deletion and linear-history rules
remain in the separate branch-protection ruleset. The existing administrator
`komojini` retains the previously configured full ruleset bypass.

They don't use it while the queue works: [nothing merges around the
queue](../../CONTRIBUTING.md#checks-and-review), urgent fixes included. A direct
push or merge starts the checks of every entry being checked again. Only when
GitHub's queue itself is down does a maintainer merge directly, and says why on
#2866.

Every push to `main` starts a run of the same checks. A maintainer's direct push
gets every check its range waits for. For commits the merge queue put there, the
run confirms that the queue checked each of them on top of a checked commit and
repeats no code check, unless one of `main`'s caches needs a refill. These runs do not block the push and nobody needs to
wait for them; they record exact-commit evidence, which official releases require
(see the [release guide](releasing.md)). Contributors with lower
access remain subject to the required checks and the pull-request workflow in
[Checks and review](../../CONTRIBUTING.md#checks-and-review).
