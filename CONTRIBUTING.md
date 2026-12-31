# Contributing to Dure

Dure is maintained by Hebbian AI. We welcome clear bug reports, focused fixes and
proposals, documentation improvements and translations. Please follow our
[Code of Conduct](CODE_OF_CONDUCT.md).

The first sections cover what a contributor needs: what you can build on your
computer, setup, running tests, finding work,
[your first pull request](#your-first-pull-request) and getting help. Platform builds, code
design, releases and the details of CI follow.

## Start here

**A documentation change needs no installation.** Edit the Markdown on GitHub or
in any editor, check it in a Markdown preview and open a pull request; CI checks
whitespace, and local links in the Markdown at the root, in
[docs/readme/](docs/readme/) (the README translations) and in `.github/`. The user
documentation at [docs.dureai.dev](https://docs.dureai.dev/en/introduction) is
built from [docs/public/](docs/public/); its [README](docs/public/README.md)
explains its pages and languages and the commands that check its links.

For code, this table shows what each operating system can build and check today.
**CI** means the public checks run it on that system. **Yes** means it works there
but CI does not run it there. **Untested** means nothing in this repository checks
it there; tell us what you find. **No** means it is not possible there yet.

| Area | Command | macOS, Apple Silicon | macOS, Intel | Linux | Windows |
| --- | --- | --- | --- | --- | --- |
| Frontend | `pnpm verify:frontend` | Yes | Untested | CI | Untested |
| Scripts and CLI | `pnpm test:scripts` | Yes | Untested | CI | Untested |
| Mobile web | `pnpm verify:push:mobile-web` | Yes | Untested | CI | Untested |
| App core and relay | `pnpm app:verify`, `pnpm relay:verify` | Yes | Untested | CI | Untested |
| Shared protocol | `pnpm hub-protocol:verify`, `pnpm hub-client:verify`, `pnpm team-qa:verify` | CI | Untested | CI | CI |
| Phone native crate | `pnpm verify:push:mobile-rust` | Untested | Untested | CI | Untested |
| Phone native crate for Android | `pnpm mobile-rust:android` | Untested | Untested | CI | Untested |
| Phone native crate for iOS | `pnpm mobile-rust:ios` | CI | Untested | No | No |
| Process sampler | `pnpm sampler:verify` | Yes | Untested | CI | CI |
| Process sampler tests and lints | `pnpm sampler:test`, `pnpm sampler:clippy` | CI | Untested | CI | CI |
| Hmux and desktop lints | `pnpm verify:push:rust-linux` | In the two rows below | No | CI | No |
| Hmux core | `pnpm verify:push:hmux-core` | CI | No | [One crate at a time](#hmux-tests-on-linux), x86_64 | No |
| Desktop crate | `pnpm verify:push:desktop` | CI | No | No | No |
| Desktop crate, compiled for Windows | `pnpm app:windows:check` | No | No | No | CI |
| Backend tests on Windows | `pnpm app:windows:test` ([cargo-nextest](https://nexte.st)) | No | No | No | CI, every night |
| Private files and pipe on Windows (makes local accounts and a drive) | `pnpm private:windows` | No | No | No | CI |
| Desktop app | `pnpm app:dev`, `pnpm build:app` | Yes | No | [With a supply](#windows-and-linux-desktop) | [With prepared inputs](#windows-and-linux-desktop) |
| iOS app | [Mobile setup](#ios-and-android) | Yes | Untested | No | No |
| Android app | [Mobile setup](#ios-and-android) | Untested | Untested | Untested | Untested |

Hmux and the desktop app link a pinned terminal core. An Apple Silicon Mac
prepares it for every target, and a Linux x86_64 computer prepares the one its
Hmux tests link. On a pull request their macOS checks run in the merge queue, and
[Checks and review](#checks-and-review) says what to write when you have no Mac.

What to install depends on what you change:

| You work on | Install |
| --- | --- |
| Documentation | Nothing. To run CI's link check locally, install [lychee](https://github.com/lycheeverse/lychee); [docs/public/](docs/public/) has [its own checks](docs/public/README.md). |
| Frontend, scripts, CLI, mobile web | Git, the Node version in [.node-version](.node-version), and Corepack, which selects the pnpm version pinned in [package.json](package.json). The script tests also need `zsh` and `python3`; macOS includes both, and on Linux install the `zsh` and `python3` packages. |
| Rust crates | [rustup](https://rustup.rs/). [rust-toolchain.toml](rust-toolchain.toml) pins Rust, its components and targets; `rustup show active-toolchain` in the checkout installs them. Only the terminal core and the terminal-state protocol, below, also need Rust 1.85.0. |
| The terminal-state protocol | Rust 1.85.0 next to the pinned toolchain, with rustfmt and clippy: `pnpm terminal-state-protocol:provision` installs it. |
| Hmux, the desktop app | An Apple Silicon Mac with Xcode Command Line Tools, and Rust 1.85.0, which builds the pinned terminal core: `rustup toolchain install 1.85.0 --profile minimal`. |
| The desktop app on Windows or Linux | The [Windows and Linux section](#windows-and-linux-desktop). |
| The iOS or Android app | The [iOS and Android section](#ios-and-android). |
| The Python smoke tests in [scripts/qa/](scripts/qa/) | `python3`. |
| The documentation figure check | Playwright's Chromium, for [check-docs-product-figures.mjs](scripts/check-docs-product-figures.mjs): `pnpm exec playwright install chromium`. |

Then follow the [development installation](#development-installation) and
[check your setup](#check-your-setup).

## Development installation

Start with Git, Node 24 (24.15.0 or a later 24 release installs the
dependencies and runs most checks; `pnpm app:driver:test`, the development app,
CI and app packaging use exactly the version in [.node-version](.node-version)), and
[rustup](https://rustup.rs/). Use the host prerequisites in the
[platform sections below](#platforms) before launching a native app.
[package.json](package.json) pins pnpm; Corepack selects that version.
[rust-toolchain.toml](rust-toolchain.toml) pins Rust, components and targets.
An initial setup needs network access to download packages and native build inputs.

Clone the public repository, or substitute your fork's URL if you plan to open a
pull request. Run the remaining commands from the repository root:

```sh
git clone https://github.com/hebbianai/dure.git
cd dure
corepack enable
pnpm install --frozen-lockfile
git config worktree.useRelativePaths true
rustup show active-toolchain
```

`worktree.useRelativePaths` (Git 2.48 or later) links the worktrees of this
checkout, such as those under `.worktrees/`, with relative paths, so they keep
working when the checkout moves or is mounted at another path. The repository
installs no Git hooks; run the [checks](#checks-and-review) yourself.

If `corepack` is unavailable, install it with `npm install --global corepack`,
then retry `corepack enable`; see the
[Corepack installation guide](https://github.com/nodejs/corepack#how-to-install).
Check `node --version` against `engines` and `pnpm --version` against
`packageManager` in `package.json`. Run Rust commands inside this checkout so
rustup uses its pinned toolchain.

### Check your setup

These typecheck, lint and test the desktop frontend. They need no Rust and no
native build:

```sh
pnpm typecheck && pnpm lint && pnpm test:src
```

If they pass, your Node and pnpm setup works. They take a few minutes. The first
`pnpm app:dev` or `pnpm build:app` compiles Hmux, the Dure CLI's backend and the
native app, which takes far longer: plan for tens of minutes on a cold cache.
Later builds reuse that output. The free disk space a build needs is described
in [building a local app](#build-and-install-a-local-app).

On an Apple Silicon Mac, continue with [running the development app](#run-the-development-app).
For a standalone `.app`, follow [building and installing a local app](#build-and-install-a-local-app).
Windows/Linux and mobile setup are described in their platform sections. UI and
copy changes need none of them: see [the frontend in a browser](#frontend-in-a-browser).

### Frontend in a browser

On macOS, Windows or Linux, after the shared setup above:

```sh
pnpm dev:frontend
```

It serves the app at the address it prints (port 5173, or the next free one),
with canned answers in place of the desktop app's native side: no projects,
agents or terminals run, and your edits show as you save them. Unlike
`pnpm dev` and `pnpm app:dev`, it builds no native components.

For the images a visible change needs, install the browser once, then capture:

```sh
pnpm exec playwright install chromium
pnpm ui:capture app --before
```

`pnpm ui:capture <fixture>` renders the app, or one of the pages
`pnpm ui:capture --list` names, in English, light and dark. `--before` also
renders it from the commit where your branch left `main` (or from
`--before <ref>`) in a temporary checkout, so the images show the change before
and after. They are written to `output/playwright/ui-capture/`. To show a
component the empty app does not reach, add a fixture page beside the others in
[scripts/qa/](scripts/qa/) and an entry for it in
[ui-capture-plan.mjs](scripts/qa/lib/ui-capture-plan.mjs); a page new on your
branch has no before, so capture it without `--before`.

## Repository map

| Directory | What it holds | Its main check |
| --- | --- | --- |
| [src/](src/) | The desktop frontend (TypeScript, React) and its seven locale catalogs | `pnpm verify:push:frontend` |
| [src-tauri/](src-tauri/) | The desktop app's native shell (Rust, Tauri) | `pnpm verify:push:desktop` |
| [hmux/](hmux/) | Hmux, the session runtime; [its README](hmux/README.md) maps its crates | `pnpm verify:push:hmux-core` |
| [crates/dure-app/](crates/dure-app/) | The app core, including the control plane | `pnpm verify:push:app-core` |
| [crates/dure-relay/](crates/dure-relay/) | The relay between phones and computers | `pnpm verify:push:relay` |
| [crates/dure-hub-protocol/](crates/dure-hub-protocol/) | The protocol the desktop and phone apps share | `pnpm verify:push:hub-protocol` |
| [cli/](cli/) | The `dure` command-line tool (Node) | `pnpm verify:push:script-tests` |
| [scripts/](scripts/) | Build, CI, release and QA tooling and their tests | `pnpm verify:push:script-tests` |
| [mobile/](mobile/) | The iOS and Android app | `pnpm verify:push:mobile-web` |
| [design/](design/) | The design charter, tokens and [writing rules](design/WRITING.md) | `pnpm verify:push:design-coverage` |
| [docs/public/](docs/public/) | The user documentation | None; [its README](docs/public/README.md) has its checks |
| [docs/maintainers/](docs/maintainers/) | Release, CI and service runbooks for maintainers | None |

The checks are the commands `pnpm gate:scope` prints, and a change usually
selects more than its directory's main one. Like CI, it compares your branch
with the commit where it left the upstream `main`: the `main` of the remote
whose URL is `hebbianai/dure`, or else `origin/main`. In a fork's clone, add
that remote once and fetch it now and then:

```sh
git remote add upstream https://github.com/hebbianai/dure.git  # once, in a fork's clone
git fetch upstream
pnpm gate:scope
pnpm verify:changed
```

`gate:scope` lists every check your change selects, with what each needs
besides Node: a Rust toolchain, macOS or Linux, or a Mac with Apple silicon,
and says which of them this computer can't run. `verify:changed` runs the
quick ones: the [architecture check](#architecture-fitness), the frontend tests
that import a changed `src` file and, on macOS or Linux, the script tests the
change selects, some of which run Rust. It then lists the checks it left out.
The script tests choose their files from commits, so commit before you run it.

## Run one test

Run one test file, or only the tests whose name matches `-t`, from the
repository root:

```sh
pnpm exec vitest run src/lib/i18n.test.ts
pnpm exec vitest run scripts/gate-scope.test.mjs -t "<test name>"
```

Each Rust workspace has its own `Cargo.toml`: [hmux/](hmux/),
[src-tauri/](src-tauri/), [mobile/src-tauri/](mobile/src-tauri/),
[orchestration/](orchestration/), [crates/dure-app/](crates/dure-app/) and each
other directory in [crates/](crates/). Name the workspace and the package:

```sh
cargo test --manifest-path crates/dure-app/Cargo.toml -p dure-control-plane --lib <test name>
cargo test --manifest-path crates/dure-app/Cargo.toml -p dure-control-plane --profile dev --test default_checkpoint <test name>
```

The first builds the full library suite. For a smaller build of a known test,
add `--features test-service` or `--features test-workflow` according to
[its module](crates/dure-app/control-plane/src/workflow_tests.rs). Unmarked
modules and tests outside that file run in `test-service`. To run the whole
library in two builds, use `pnpm app:verify:library`.

The second command starts real backends, so it [builds them optimized](#checks-and-review).

`rust-version` in a package's `Cargo.toml` is the oldest Rust that builds the
package with its locked dependencies, and clippy leaves out lints for newer
versions. Some lines are still lower than their code needs, because raising them
turns on lints that the code doesn't pass yet
([#4772](https://github.com/hebbianai/dure/issues/4772)). Whatever the line says,
the checks use the pinned toolchain; only `verify:push:terminal-state-protocol`
and the build of the terminal core use Rust 1.85.0.

`pnpm verify:push:desktop` needs an Apple Silicon Mac. The Hmux tests that link
the terminal core run there and [on Linux x86_64](#hmux-tests-on-linux).

### Add a control plane test

Start in a standalone test program so editing one case only rebuilds its
program. From the repository root, give the area and the test a name.

```sh
node scripts/new-control-plane-test.mjs boot_clock counts_sleep
node scripts/new-control-plane-test.mjs workflow_recovery resumes_after_restart
```

The script appends a case to `control-plane/tests/<area>.rs` or creates the
program. It prints the command to run it. Replace the failing `todo!` with
your check. Cargo and `pnpm app:verify:programs` discover the program.

A new program can load the matching self-contained source file by path.
For code with other dependencies, use the public API or wire just the
modules you need. Start a new workflow area with `workflow_` to get a
disposable backend. Keep cases under `src/` or `src/workflow_tests/` only
when they need private live service state.

On Windows, build the shell fixture once before running a workflow program.
Repeat this step after clearing the build directory.

```sh
cargo build --locked --manifest-path crates/dure-app/Cargo.toml -p dure-control-plane --example fixture_script
```

## Find work

Issues labelled
[good first issue](https://github.com/hebbianai/dure/labels/good%20first%20issue)
are small and self-contained.
[help wanted](https://github.com/hebbianai/dure/labels/help%20wanted) marks issues
that maintainers would like a contributor to take. Other labels:

| Label | Meaning |
| --- | --- |
| `bug`, `enhancement`, `documentation` | A defect, a feature or improvement, a documentation change. |
| `platform:macos`, `platform:windows`, `platform:linux`, `platform:ios`, `platform:android` | The platform the issue concerns. [Start here](#start-here) shows what you can build on yours. |
| `roadmap` | Planned product work that maintainers carry out. Ask in the issue before you start on one. |
| `lead:claimed` | Maintainers are working on the issue. Pick another one, or comment if you want to help. |
| `needs:founder` | The issue waits for a product decision. Wait for it before you write code. |
| `source:feedback`, `feedback:bug`, `feedback:idea`, `feedback:crash` | Sent from inside the app. |

To take an issue, comment that you are working on it and, for a larger change,
how you plan to do it. An open pull request that names the issue is a claim too,
and maintainers don't start on an issue that someone else has claimed. A claim
lasts two weeks: when an issue has had no pull request, draft or update from its
claimant for that long, someone else may take it. If you stop, say so in the
issue.

## Issues and proposals

Search [existing issues](https://github.com/hebbianai/dure/issues) before opening
a report. Use the [issue forms](https://github.com/hebbianai/dure/issues/new/choose)
to include the app version, environment, reproduction steps, and expected and
actual behavior. For a substantial change, discuss the problem in an issue
before investing in an implementation.

Remove credentials, private conversations, customer data and identifying file
paths from screenshots and logs. Report suspected vulnerabilities through the
private channel in [SECURITY.md](SECURITY.md).

## Your first pull request

1. Fork this repository and clone your fork.
2. Create a topic branch from the current `main`, for example
   `git switch -c docs/clarify-installation`.
3. Make one focused change. Preserve existing copyright and third-party notices.
4. Run the checks your change selects (`pnpm gate:scope` lists them and
   `pnpm verify:changed` runs the quick ones, see the
   [repository map](#repository-map)), preview changed documentation and run
   `git diff --check`. Describe the checks you actually performed and their limits.
5. Push your branch to your fork and open a pull request against
   `hebbianai/dure:main`, titled as [described below](#pull-request-titles). Fill
   in the template: the problem, the change, how you checked it and on which
   platforms; link a related issue when one exists. Keep **Allow edits by
   maintainers** checked.
6. Address any review feedback and wait for the required checks. Maintainers
   decide when a pull request is ready to merge.

   When your account is new to GitHub and nothing of yours is merged here yet,
   GitHub holds your pull request's workflow runs until a maintainer approves
   them. Until then, `Public repository checks` shows as *Expected*, and you
   don't need to do anything. [Pending or red checks](#pending-or-red-checks)
   lists the other reasons a check can wait or fail without a fault in your
   change.

English is the canonical documentation language. The English [README](README.md)
lives at the root; the six translations live in [docs/readme/](docs/readme/), and
the images all seven share live in [docs/readme/media/](docs/readme/media/). Files
in `public/` ship inside the desktop app, so README media does not belong there.
Keep facts consistent across all seven languages when changing shared product
information. If you cannot update a translation confidently, call that out in the
pull request so a maintainer can coordinate it. Translation corrections for one
language are also welcome. Do not claim availability for unreleased source,
platforms or features. The user documentation in [docs/public/](docs/public/) has
its own four languages, described in its [README](docs/public/README.md).

App text is different: English is enough, as
[Changing UI text](#changing-ui-text) describes. Desktop text goes in
[src/locales/](src/locales/) and phone text in
[mobile/src/locales/](mobile/src/locales/). Follow the
[writing rules](design/WRITING.md), and name in the pull request any language
whose entries need a check by a native speaker.

### Pending or red checks

Setting a label, starting a workflow and rerunning a job all need write access
to this repository. From a fork, ask for them in a comment on the pull request.

- **`Public repository checks` is *Expected*.** Its runs wait for a
  maintainer's approval (step 6). A pull request with conflicts starts no run
  at all: merge `main` into your branch and push.
- **`Hosted macOS turn` waits.** Hosted macOS runners go to `main`, its merge
  queue and releases first, and the wait can take hours. It never fails a check.
- **`macOS checks run in the merge queue`.** That is no failure: the merge queue
  runs those checks. Its summary says how to run them on the pull request.
- **A job failed for a reason outside your change**, such as a flaky test or a
  download error. Name the job in a comment, and a maintainer reruns it, or push
  again: `git commit --allow-empty -m "ci: rerun"`.
- **`Dependency advisories` failed, and its summary says it is not from this pull
  request.** A new advisory hit a dependency of `main`. Maintainers fix it there;
  push again once `main` passes.
- **The merge queue gave the pull request back.** The queue checks your change
  on top of the latest `main`. When those checks fail, a comment on the pull
  request names the failed jobs and links the run. Fix what failed, or merge
  `main` into your branch for a conflict, and a maintainer queues it again.

Maintainers follow [the steps for pull requests from
forks](docs/maintainers/fork-pull-requests.md).

## Get help

- A question about building, contributing or using Dure: ask in
  [GitHub Discussions](https://github.com/hebbianai/dure/discussions/categories/q-a)
  or on [Discord](https://discord.gg/aTuRV6DXhb).
- A bug or a feature proposal: use the
  [issue forms](https://github.com/hebbianai/dure/issues/new/choose).
- A vulnerability: use the private route in [SECURITY.md](SECURITY.md), never a
  public issue.
- A question about your pull request: ask in the pull request.

Maintainers read new questions, issues and pull requests and answer as time
allows. If your pull request has had no response for a week, comment on it to ask
for a review. Keep **Allow edits by maintainers** checked on your pull request:
maintainers may push small fixes to your branch, or merge `main` into it when it
conflicts, so it can merge without another round trip.

## Platforms

The desktop source in [src/](src/) and [src-tauri/](src-tauri/) covers macOS,
Windows and Linux. The [mobile/](mobile/) project contains the iOS and Android
client. Shared runtime and protocol changes can affect several platforms.

| Platform | Development entrypoints | Current verification and distribution |
| --- | --- | --- |
| macOS, Apple Silicon | `pnpm app:dev`, `pnpm build:app` | Anonymous source app build and isolated background native smoke verified. Official desktop download available. |
| Windows, x86_64 MSVC | `pnpm app:windows:doctor`, `pnpm app:windows:verify`, `pnpm app:windows:build` | The [Windows desktop workflow](.github/workflows/windows-desktop.yml) builds an unsigned x64 NSIS installer, installs it, opens a terminal in the app, uninstalls it, and runs the app's own Rust tests and lint on a Windows runner. Its installer artifact is a preview, not an official public release. |
| Linux, x86_64 and arm64 | `pnpm app:linux:doctor`, `pnpm app:linux:build` with a [prepared supply](#windows-and-linux-desktop) | The [Linux package workflow](.github/workflows/linux-desktop.yml) builds AppImage and Debian packages for both architectures on Ubuntu 22.04 and starts each architecture's AppImage under a virtual display. The packages carry the Dure CLI and its backend, which the app installs on first start. Every release since v0.2.63 publishes both packages as a public beta, signed for the in-app updater. On x86_64, clean Ubuntu 24.04 containers were verified natively: the `.deb` installs, both packages open a terminal, run `dure ls` and start a managed agent, and the app updated each package from v0.2.123 to v0.2.124 in place. Not verified: arm64 hardware and a desktop with a GPU or a Wayland session. |
| iOS | `pnpm --dir mobile tauri ios dev` | Mobile source and Xcode project included. Web tests, shared protocol checks, the native crate's tests on Linux and the link of its library for iOS run in CI; device builds, signing and distribution require their own verification. |
| Android | `pnpm --dir mobile android:dev` | Mobile source and Gradle project included. Web tests, shared protocol checks, the native crate's tests on Linux and its compile check for Android run in CI; emulator/device builds and distribution require their own verification. |

### macOS desktop

The current automatic native bootstrap and `build:app` support Apple Silicon.
Install Xcode Command Line Tools and finish its installer before continuing:

```sh
xcode-select --install
```

The desktop app's dictation builds [whisper.cpp](https://github.com/ggml-org/whisper.cpp)
from source, which needs CMake; the Command Line Tools do not bring it:

```sh
brew install cmake
```

On macOS a small app of its own, "Dure Dictation", opens the microphone, because
the system gives Dure's permissions to every program in its terminals too. App
packaging builds it; for `pnpm tauri dev`, build it once with
`node scripts/stage-dictation-helper.mjs`. Its permission is separate from a
release's.

Use the [official Node macOS binary](https://nodejs.org/download/release/)
matching `.node-version` for app packaging; the bundled executable must depend
only on macOS system libraries (on Linux, the official Node Linux binary, which
links only the C and C++ runtime). `pnpm build:app` checks the Node it runs
with before it builds and says which download to use. Complete the [shared setup](#development-installation).
Install and sign in to a supported coding-agent CLI to use agents in the app;
provider accounts and subscriptions are your own.

#### Run the development app

From the repository root:

```sh
pnpm app:dev
```

The launcher prepares the development Hmux runtime and Dure CLI, starts the
frontend and native app, and prints its log path after readiness. The first
launch compiles native components and can take longer than later launches.
There is no separate global Hmux or Dure CLI installation step for this workflow.
Use the full launcher for desktop development. `pnpm dev` builds the
development Hmux runtime and CLI, then serves the frontend without launching the
native app; for frontend work alone, use [`pnpm dev:frontend`](#frontend-in-a-browser).

Each checkout gets a development app channel. The supervisor continues running
independently of the launching terminal, so closing that terminal does not stop
it. Quit the development app to stop it; its supervisor ends with it.

A development channel shares your ordinary Dure data in `~/.dure`: its agents,
projects and sessions are the ones your installed Dure shows. To keep the
development app apart from them, give it a Dure home and a session discovery
root of its own:

```sh
DURE_HOME="$(mktemp -d)" HMUX_DISCOVERY_ROOT="$(mktemp -d)" pnpm app:dev
```

The launcher keeps the discovery root only together with a `DURE_HOME` other than
`~/.dure`. Coding-agent CLIs still use the sign-ins in your home directory.
Automated runtime QA also uses a disposable `HOME`, through the existing QA
runners.

#### Build and install a local app

Commit your changes on your topic branch, check that the tracked tree is clean
with `git status --short`, then run:

```sh
pnpm build:app
```

Packaging requires a clean tracked source tree. The command builds the frontend,
Hmux, remote helpers, CLI and native app. It writes
`src-tauri/target/release/bundle/macos/Dure.app` without publisher signing,
notarization or updater artifacts. It does not install or launch the app.
After a successful build, open it in place:

```sh
open src-tauri/target/release/bundle/macos/Dure.app
```

For a Finder installation, reveal the result with
`open -R src-tauri/target/release/bundle/macos/Dure.app`, then copy it into
`~/Applications` or `/Applications`. Check any replacement prompt if you already
have Dure installed. To keep the app you replace for a deliberate rollback, run
`node scripts/retain-app-backup.mjs` first. It stores a `.app-backup` copy that
macOS does not launch; any `.app` copy with Dure's identity can start and take
over shared state. This packaged app uses Dure's normal application identity
and data; changing its filename does not create a separate development channel.
Use macOS's per-app approval if it asks to allow your local build, as described in
[the installation guide](https://docs.dureai.dev/en/install).

Rebuilding from source does not require publisher signing keys or GitHub
credentials; the pinned native inputs are downloaded from a public release and
verified. [Official downloads](https://www.dureai.dev/download/mac/) are available
for users who want the distributed build.

The build checks free disk space and concurrent reservations before it starts.
It asks for a floor that stays free plus a budget for what the build can write.
On a personal machine the floor is 10 GiB, or 5 GiB for a frontend build, so a
fresh checkout needs this much free space, plus what other running builds have
reserved:

| Command | Free space needed |
| --- | --- |
| `pnpm verify:frontend`, `pnpm build:frontend` | 15 GiB |
| `pnpm app:dev` | 30 GiB |
| `pnpm build:app` | 60 GiB |

A rebuild requests its budget minus the warm output a completed cargo build
already left in its own target directories, and never less than 8 GiB; the
admission line and any refusal name the warm output counted. To use another
floor, set `DURE_BUILD_FLOOR_GIB` to a whole number of GiB. The floors and
budgets are defined in [disk-space.mjs](scripts/lib/disk-space.mjs). Follow the
actual refusal message instead of bypassing admission.

On a personal machine, admission never removes anything. A refusal names the
shortfall and the `pnpm disk:gc` command that would remove the build outputs of
your other landed, clean, idle worktrees; run it without `--apply` first to see
what it would remove. `pnpm disk:status` shows free space and what could be
reclaimed without deleting anything. Refusals and `pnpm disk:status` show up to
eight reservation holders, including PID, worktree, build class, reserved size,
elapsed age and observed liveness. `pnpm disk:status --json` provides the same
bounded snapshot. Older reservations may identify only the main checkout or an
unknown class. Age is not a completion estimate: live reservations remain held
until their owner releases them or exits; an unknown process observation is not
proof of exit. Wait for a listed build to finish, or stop one you no longer
need, then retry, rather than repeatedly rerunning the refused command.

A machine where many worktrees build at the same time can opt in as a shared
build host: set `DURE_SHARED_BUILD_HOST=1` in the build's environment, or write
`{"host": "shared"}` to `~/.dure/build-storage-host.json` for every build of
that account. The variable reaches only the builds that inherit it; the file
also covers builds that a background process starts. A shared build host keeps a 60 GiB floor for every build, so a
fresh `pnpm build:app` there needs 110 GiB. When a build is short, admission
first removes the build outputs of landed, clean, idle worktrees, then checks
again. `DURE_SHARED_BUILD_HOST=0` treats the machine as personal for one build.

To preserve generated caches on a shared build host, set
`DURE_BUILD_PRESERVE_CACHES=1` in the build's environment. Admission then
refuses insufficient capacity before automatic reclamation, while retaining the
same floor, build budget and peer reservations. The setting is inherited by
child build commands. For example, on macOS/Linux:
`DURE_BUILD_PRESERVE_CACHES=1 pnpm build:app`. This does not change explicit
`pnpm disk:gc` operations; do not run those when preserving caches.

A source tree that is not a git checkout, such as an exported release archive,
is admitted against its own volume with the same floor, budget and reservations.
Automatic reclamation and the `pnpm disk:*` commands need a git checkout, so a
refused build there names the shortfall without reclaiming anything.

For frontend-only work, `pnpm build:frontend` builds the web UI. It does not
produce the native desktop app.

#### CLI during development

The macOS development launcher prepares a CLI for its own channel. Terminals
opened in that app receive the channel's tool paths. Use `dure --help` there, or
`node cli/dure.mjs --help` from the repository root to inspect source CLI usage.
See [cli/README.md](cli/README.md) for installation and bundle details. The
separate `pnpm dure:install` command installs the CLI; it does not install the
GUI and is not required before `pnpm app:dev`.

### Windows and Linux desktop

Install the [Tauri system prerequisites](https://v2.tauri.app/start/prerequisites/)
for your host. Windows requires the MSVC C++ tools and WebView2; Dure's bootstrap
also expects Git for Windows with Git Bash on PATH and the x86_64 MSVC Rust host.
[windows-desktop-doctor.mjs](scripts/qa/windows-desktop-doctor.mjs) checks the
commands and the Rust host, not MSVC or WebView2, and says how to install what
is missing. Linux requires the GTK, WebKitGTK and other packages checked by
[linux-desktop-doctor.sh](scripts/qa/linux-desktop-doctor.sh). The app's
dictation builds whisper.cpp from source on every host: Windows needs CMake and
LLVM (for libclang) on PATH, and the Linux doctor checks for CMake and ALSA's
headers.

Complete the [shared setup](#development-installation), then run the doctor
for your native host:

```sh
# Windows x86_64, with MSVC and Git Bash available on PATH
pnpm app:windows:doctor
```

```sh
# Linux x86_64 or arm64
pnpm app:linux:doctor
```

The Linux doctor prints the missing commands/packages and its Ubuntu install
command. A successful doctor verifies host prerequisites, not the complete
native artifact supply. A Windows desktop build also needs native inputs that
only a Mac with Apple silicon builds, and a Linux desktop build needs a Linux
supply, which a Mac with Apple silicon or Linux x86_64 builds; see
[without a Mac with Apple silicon](#without-a-mac-with-apple-silicon) for the
prepared ones to use. Once those inputs are in place, run the matching
`pnpm app:windows:verify` / `pnpm app:windows:build` commands. The build command
creates the NSIS installer; it does not install it. The
[Windows desktop workflow](.github/workflows/windows-desktop.yml) prepares the
reviewed native inputs, builds the installer, installs, uses and uninstalls it,
uploads the x64 installer as a workflow artifact, and runs the app's own Rust
tests and lint. The unsigned installer
uses the configured WebView2 download bootstrapper and is not an official
distribution.

A Linux package needs its Hmux sidecars, Linux SSH host runtimes and remote
checkout helper from a Mac with Apple silicon or a Linux x86_64 computer. There,
in a clean checkout, run
`node scripts/linux-desktop-supply.mjs supply <new-directory>`. Copy that
directory to the Linux host if it is another one, check out the same commit
cleanly and run
`DURE_LINUX_SUPPLY_DIR=<directory> pnpm app:linux:build`. It checks the
supply's receipt and digests, stages the static sidecars, stages the Dure CLI
payload (a release build of the control-plane backend plus the Node binary that
runs the build), builds the AppImage and Debian packages, adds the CLI payload
to both and restores the static executables that the AppImage tooling rewrites.
It does not install them. The packaged desktop executable is `dure-desktop`;
`dure` is the CLI the app installs into `~/.local/share/hebbian-ide-cli` on its first start, and `dure install --global` from there adds it to `~/.local/bin`. `pnpm app:linux:verify` still
needs a Ghostty proof for the GNU target, which no host prepares. The
[Linux package workflow](.github/workflows/linux-desktop.yml) builds the same
unsigned packages, and the supply, for any commit.

The source entrypoints do not yet constitute a verified standalone Windows/Linux
bootstrap; report missing prerequisites with the target and commit. Use
[the frontend in a browser](#frontend-in-a-browser) and the
[public source checks](#checks-and-review) for frontend and shared-code contributions
that do not require a native desktop build.

### Without a Mac with Apple silicon

Hmux links the Ghostty VT core from a proof, which
[ensure-ghostty-vt-proof.mjs](scripts/ensure-ghostty-vt-proof.mjs) builds with a
hash-checked Zig toolchain. A Mac with Apple silicon builds the proof for every
target. A Linux x86_64 computer builds the ones for `x86_64-unknown-linux-musl`
and `aarch64-unknown-linux-musl`, the static targets that Dure ships, with the
same bytes; the proof script pins those bytes, so either host builds a proof
with others once more and refuses it if it differs again. That is enough to test Hmux and to build the Linux desktop supply.
The Windows proof also needs a reviewed `rust-objcopy`, a macOS ARM64
executable:

| Command | Without a Mac with Apple silicon |
| --- | --- |
| Hmux tests that link the core | [On Linux x86_64](#hmux-tests-on-linux) |
| `pnpm app:windows:verify`, `pnpm app:windows:build` | On Windows x86_64, with a Windows supply |
| `pnpm app:linux:build` | On Linux, with a Linux supply of the same commit |
| `pnpm app:linux:verify` | Not on Linux yet |
| `node scripts/linux-desktop-supply.mjs supply` | On Linux x86_64 |
| `pnpm app:dev`, `pnpm build:app` | Only on a Mac with Apple silicon |

Where a host cannot build a proof, the step that prepares it stops and says which
prepared input works there. The [Windows desktop workflow](.github/workflows/windows-desktop.yml)
and the [Linux package workflow](.github/workflows/linux-desktop.yml) build
these inputs on a hosted Mac and a hosted Linux runner, and upload them as
workflow artifacts, kept for 7 and 14 days. The Windows workflow runs every night on `main`. Download an artifact with
the [GitHub CLI](https://cli.github.com/), signed in to any GitHub account, into
a folder outside your checkout:

```sh
# The Windows supply of the latest nightly run that passed, and the commit it built
run=$(gh run list -R hebbianai/dure --workflow windows-desktop.yml --event schedule \
  --status success --limit 1 --json databaseId --jq '.[0].databaseId')
gh run view "$run" -R hebbianai/dure --json headSha --jq .headSha
gh run download "$run" -R hebbianai/dure -n "windows-desktop-supply-$run" -D windows-supply
```

On Windows, in Git Bash, unpack its two archives into their own folders and name
them in the build's environment, as the workflow's own build does:

```sh
mkdir ghostty-proof checkout-helper
tar -xzf windows-supply/ghostty-proof.tar.gz -C ghostty-proof
tar -xzf windows-supply/checkout-helper.tar.gz -C checkout-helper
# pwd -W prints the folder as a Windows path (C:/...), which native programs read
export HMUX_GHOSTTY_VT_PROOF_PREFIX="$(pwd -W)/ghostty-proof"
export DURE_CHECKOUT_HELPER_ARTIFACT_ROOT="$(pwd -W)/checkout-helper"
cd <your checkout>
pnpm app:windows:verify
```

The checkout must be clean, so keep those folders outside it. Each input is
checked against its receipt before it is used. The proof stays valid until the
pinned Ghostty recipe changes. The checkout helpers are valid for the commit the
run built and for a commit that changes only `src/`, `src-tauri/` or `docs/`
after it, so start your branch from that commit.

A Linux supply is valid only for the commit it was built from, which its
`receipt.json` names as `sourceCommit`. A run of the Linux package workflow
uploads it as `linux-packages-<run>-supply`, holding `linux-supply.tar.gz`,
beside the finished packages. Unpack it, check out that commit cleanly and run
`DURE_LINUX_SUPPLY_DIR=<folder> pnpm app:linux:build`. A run for a pull request
builds the pull request merged into `main`, a commit you may not be able to
fetch, so use a run started by hand for the commit you want.

To build your own branch, enable Actions on your fork and start a workflow there,
for example `gh workflow run windows-desktop.yml -R <owner>/dure --ref <branch>`
or `gh workflow run linux-desktop.yml -R <owner>/dure --ref <branch>`. The
Windows one takes a hosted macOS runner for its inputs. Frontend and
shared-code checks need none of this. In your pull request, say which native
checks you could not run.

#### Hmux tests on Linux

On Linux x86_64 with Node, `curl`, `xz`, `python3` and `shasum`, install the
Rust version that builds the proof once. Then run the tests of the crates that
link the terminal core as CI's `Hmux tests on Linux` does: as static programs of
the musl target, through the wrapper that prepares the core. `pnpm
hmux:test:workspace` runs the other crates' tests:

```sh
rustup toolchain install 1.85.0 --profile minimal
CARGO_BUILD_TARGET=x86_64-unknown-linux-musl \
  sh scripts/with-hmux-build-environment.sh x86_64-unknown-linux-musl -- \
  pnpm hmux:test:ghostty
```

The first run downloads about 115 MB and builds the core; later runs take it from
`~/.cache/Dure/ghostty-vt`.

### iOS and Android

The mobile project has its own [package manifest](mobile/package.json) and
[lockfile](mobile/pnpm-lock.yaml). Install root dependencies first, then run:

```sh
pnpm --dir mobile install --frozen-lockfile
pnpm verify:push:mobile-web
```

This checks mobile lint, tests and its web build. For native development, follow
[Tauri's mobile prerequisites](https://v2.tauri.app/start/prerequisites/#configure-for-mobile-targets):
iOS needs macOS with full Xcode (phone releases are built with Xcode 27.2);
Android needs its SDK/NDK and Java toolchain. Select one native workflow:

```sh
# iOS simulator or device through Tauri (macOS + Xcode)
pnpm --dir mobile tauri ios dev
```

```sh
# Android emulator or connected device (Android SDK/NDK + Java)
pnpm --dir mobile android:dev
```

#### iOS signing

Start with the simulator: run `pnpm --dir mobile tauri ios dev` and pick one,
or name it, as in `pnpm --dir mobile tauri ios dev 'iPhone 17'`. Xcode signs
simulator builds to run locally, so Dure's checked-in team and App ID need no
Apple account there. The project builds for arm64 only, so the simulator needs
a Mac with Apple silicon.

A physical iPhone needs your own team and App ID, because Dure's App ID and App
Group belong to Dure's team. The app uses Push Notifications, which needs a
paid Apple Developer Program membership. Sign in to Xcode with an Apple Account
on that team and put both values in
`mobile/src-tauri/gen/apple/Signing.local.xcconfig`, which git ignores:

```text
DURE_DEVELOPMENT_TEAM = ABCDE12345
DURE_BUNDLE_IDENTIFIER = com.example.dure
```

Then run the app through the `ios:own-team` wrapper, which takes `dev`, `build`
or `run` and Tauri's options after it:

```sh
pnpm --dir mobile ios:own-team dev 'My iPhone'
```

The notification service extension and the App Group (`group.` and your App ID)
follow [Signing.xcconfig](mobile/src-tauri/gen/apple/Signing.xcconfig), and the
wrapper gives Tauri the same team and App ID for the app itself. While the file
exists, use the wrapper for the simulator too: plain `tauri ios` would give the
app Dure's App ID again and the extension yours. Tauri writes the team and App
ID into `project.pbxproj`; leave them out of commits. Dure's push service
sends alerts for Dure's App ID only, so a build under another team gets none.

The separate `pnpm --dir mobile ios:dev` wrapper builds a debug archive, verifies
its push-signing configuration, installs it on a physical iPhone and launches it.
It requires Dure's fixed `dev.hebbian.ide.mobile` App ID and a matching APNs
provisioning profile, as checked by
[ios-push-signing.mjs](scripts/ios-push-signing.mjs). It is intended for maintainers
with that provisioning, and like `ios:build:app-store` it refuses to run while a
`Signing.local.xcconfig` exists. With multiple iPhones connected, maintainers can
select one with `pnpm --dir mobile ios:dev 'My iPhone'`.
Native projects already exist under `mobile/src-tauri/gen/`; review generated
project and signing changes before committing them.

For mobile Rust changes, use `pnpm verify:push:mobile-rust` on a suitably
provisioned host and run the relevant device/simulator smoke. CI runs the same
checks and compiles the crate for Android (`pnpm mobile-rust:android`) on Linux,
and the merge queue also builds and links its library for iOS; on a Mac with
Xcode, `pnpm mobile-rust:ios` does the same. The library links without the
app's Objective-C, so Rust can't name a function that only the app defines: the
app hands it over instead, as `SecretSheet.m` does. Include the device,
OS/SDK versions, source commit and observed behavior in the pull request. An
iOS or Android release requires device acceptance and platform distribution
credentials; neither is supplied by the public CI jobs.

Before the change that sets an iOS release's version, run `pnpm mobile-rust:ios`
on the commit you release, on a Mac with the release's Xcode. If it fails, fix
that first: the App Store build (`pnpm --dir mobile ios:build:app-store`) would
stop at the same error. Upload only what that build finished.

When a phone release shows something new that a computer's hub serves, such as
a request, a catalog field or a session flag, the change that sets that
release's version also raises `NEWEST_PHONE_FEATURE` in
[hello.rs](crates/dure-hub-protocol/src/hello.rs). Phones with a lower number
then say that the computer has features their version can't show. Raising it
with the release rather than with the feature keeps them quiet until a version
that shows the feature is on its way to the store.

## Changing UI text

The app's words live in translation catalogs, not in components. English is
canonical, and it is the only language a pull request needs: maintainers add
the other six after merge, and until then the app shows the English text.

- Show text with `t()` and a semantic ID: dotted lowerCamel segments named
  after the feature, such as `t("agents.heldPrompts.send")`. Values fill
  placeholders: `t("agents.chat.draftMovePending", { name })` with `{name}` in
  the text. Never use English sentences or Korean text as a key.
- Add an ID with `pnpm i18n:add <id> "<English text>"`. It writes the entry
  into the file under `src/locales/en/` that holds the ID's nearest neighbours
  and lists the ID in `src/locales/pending-translations.json`, which the checks
  accept in place of the other six catalogs. When no file has an ID with the
  same first segment yet, name one with `--file src/locales/en/<file>.ts`.
- Edit an entry's English in its file to reword it. When the meaning changes,
  add a new ID instead and remove the old one, so no language keeps the old
  meaning.
- Remove an ID nothing uses any more with `pnpm i18n:remove <id>`. It deletes
  the ID from all seven catalogs and from the pending list.
- The phone app keeps its English and Korean in `mobile/src/locales/`; add
  `--phone` to either command.
- Check the catalogs with `pnpm exec vitest run --project src src/locales`, and
  the phone's with `pnpm --dir mobile exec vitest run src/locales`. A failure
  names the file to edit and the command to run.

If you write one of the other languages, add its entries in the same pull
request. An ID stays in the pending list until every language has it; the check
tells you when to take it out.

## Code design

Flexibility and extensibility are primary design goals. Keep structures simple
so new providers, platforms and clients can build on existing code with limited
changes. Preserve correctness and compatibility as the system evolves. These
principles apply to both human contributors and coding agents.

- Search for existing implementations, utilities and components before adding
  code. Reuse or extend them when their contracts fit. When repeated behavior has
  the same contract, extract the shared part and migrate its callers together;
  similar syntax alone does not justify coupling unrelated behavior.
- Compose small, cohesive functions, components and modules with clear
  responsibilities. Keep dependencies and data flow explicit, and separate core
  decisions from I/O and platform mechanics through the existing boundaries.
- Use narrow, typed contracts that hide implementation details. Keep provider,
  platform and transport differences in their adapters so adding an implementation
  does not spread special cases through shared code.
- Introduce an abstraction, extension point, registry or configuration option
  when it removes existing complexity or serves a second real consumer with
  verified behavior. Avoid speculative frameworks and options for hypothetical
  future requirements; evolve the structure when a concrete need appears.
- Prefer direct, readable code with few layers of indirection. Keep related
  behavior together; splitting files, shortening code or adding a wrapper is
  useful only when it makes responsibilities, reuse or change easier to understand.
- When changing shared code, inspect its real consumers and verify their behavior
  at the affected contracts, including failure cases and supported platforms.
  Keep improvements focused and preserve existing behavior outside the change.
- Uncertainty alone is no reason to block a request.
  Block only a request that would lose or mix up data, allow unauthorized
  access or execution, cause unwanted charges or repeated irreversible
  actions, or exhaust resources other work needs. Recheck the facts before
  refusing and recover automatically when the risk clears. If a reply is
  missing, check the receipt first and repeat the action only if it had no
  effect or the same request cannot take effect twice. Record the reason and
  retry outcome locally and give the person one clear next step if needed.
  For each new check, name the harm and test a harmless case such as an
  unchanged file with a new timestamp.
- Use English for new code comments, test names and everything scripts, gates
  and the CLI print, error and assertion messages included. Existing Korean
  comments can stay until you edit them. Korean text that a test or QA client
  sends or compares is test data and stays.
  [hangul-output.test.mjs](scripts/lib/hangul-output.test.mjs) refuses Korean
  strings in the source of `scripts/` and `cli/`, and Korean output, thrown
  errors, test titles and assertion messages in their tests and QA clients. In
  `src/` and `mobile/src/`, the [architecture fitness](#architecture-fitness)
  check refuses a new Korean test title.

### Backend capabilities

A backend advertises its operations and features as capability names in
`cli/lib/control-plane-build-identity.json`. Clients and backends update
independently, and every reader refuses a list longer than its own limit.

- A build advertises only what the oldest reader still in use accepts. Readers
  accept as many capabilities as `cli/lib/backend-capability-accept-limit.json`
  allows. Builds list at most `cli/lib/backend-capability-limit.json`, which
  stays within what the oldest reader in use accepts. Raising it is a staged change:
  readers learn the larger limit first, and builds advertise more only once those
  readers are in use. The pull request that raises it names the oldest release
  that breaks.
- A change that an older reader can't read adds a compatibility note to
  `scripts/lib/release-notes.mjs`. The first release that has the change then
  says in its notes who must restart or update. `cli/lib/older-readers.mjs`
  holds what readers older than 0.2.94 accept and the words for it, so
  `dure doctor` names the same fix next to each older integration it finds.
- A new subsystem takes one capability and negotiates its finer features inside
  its own contract, as `phone_hub.v1` does and the planned `team.v1` will. A new
  feature of an existing operation takes its own capability only when an older
  backend would refuse or misread the request without it.
- `scripts/backend-capability-limits.test.mjs` keeps 16 slots free and states
  the current limits.

### Hmux capabilities

A Hmux Host lists its capabilities in its discovery manifest, a client asks for
some of them in its hello, and the Host answers with the ones it selected. Hosts,
clients and the readers between them update independently, and every reader
refuses a list longer than its own limit.

- Both limits live in `hmux/crates/hmux-session-protocol/src/capability_limits.rs`.
  Readers accept `MAX_ACCEPTED_CAPABILITIES_V1` in a manifest, a hello or a
  hello_ack; readers that predate it accept 64. A build lists at most
  `MAX_ADVERTISED_CAPABILITIES_V1`, which stays within what the oldest reader in
  use accepts. A Host checks it when it creates a session, and a client when it
  builds its hello. `every_unix_host_lists_no_more_than_older_readers_accept` in
  `hmux-runtime` names the count for Unix Hosts, which list the most. The
  desktop's remote catalog check (`src/lib/hmux/remote/remoteHmuxBroker.ts`)
  accepts the same 256.
- Raising the advertised limit is a staged change, as for backend capabilities.
  The pull request that raises it names the oldest release that breaks and adds
  the compatibility note to `scripts/lib/release-notes.mjs`.
- Everything that reads a discovery root reads each Host's whole list: the
  desktop app, the backend, the `hmux` CLI with its remote and phone gateways,
  and the Hmux runtime's own broker and cleanup. A reader that refuses a
  manifest acts as if that session were not there: it leaves it out of lists,
  can't attach to it and lets a new standalone session take its name. Its
  cleanup keeps such a session; cleanup in readers that predate that rule may
  remove it once it has exited. A phone counts only its hello_acks, which list
  no more than its own hello asked for.
- Every public Host offers the capabilities in `IMPLIED_CAPABILITIES_V1` when
  their parent (another capability or the managed session class) applies.
  Read a Host's list through `lists_capability`, even in the Host itself.
  The Host selects requested names even when it omits them from the manifest.
  Hosts still list the names older clients need to report turns safely and
  recognize successful launches with provider environment changes. A
  capability added later than its parent never joins a group.
- Retiring a capability that no supported peer needs any more buys room without
  a raise. Retired names are listed in `RETIRED_CAPABILITIES_V1`, no Host lists
  them, and a retired name never comes back with another meaning, because an
  older client may still ask for it. `oldest_public_peer` in `hmux-runtime` runs
  the oldest public `hmux` (v0.2.29) and the last one before implied names
  (v0.2.129) against this build's Hosts. Its header explains how to build the
  old peers and run these tests, which are ignored by default.

### Store changes

The app's store (`crates/dure-app/sqlite`) and a team's store
(`crates/dure-app/team-sqlite`) change one numbered step at a time. Each lists
its steps in `store-steps.sql` beside its crate: the SQL every step runs, oldest
first.

- A new step goes at the end and takes the number after main's newest. In the
  app's store it is one more arm of `initialize_or_migrate` in
  `sqlite/src/schema.rs`, whose statements `CURRENT_SCHEMA_STATEMENTS` also
  gets, and the `CURRENT_STORE_*_VERSION` constants in
  `crates/dure-app/src/domain_store.rs` take its number. In a team's store it is
  one more entry of `MIGRATIONS` in `team-sqlite/src/file.rs`.
- A new app store is what the steps make of the oldest: the same versions, the
  same SQL for every table, index, view and trigger, columns in the same order,
  and the same rows. A test in `sqlite/src/schema/migration/shape.rs` makes
  both, names each that differs and shows where. A team's store makes a new
  file by running every step, so its two can't differ.
- A step that is on main never changes, moves or goes away. A change to what it
  made is another step.
- Each store's `store_steps` test fails while its list and its code differ, and
  prints the sections the list lacks. `pnpm store:write` runs both tests and
  writes the lists.
- `pnpm store:check` compares the lists with the fetched upstream main and names
  the next free number. It says whether each new step is `additive` (a new
  table, an index that can't refuse rows already stored, a new column that
  SQLite adds whatever rows the table holds) or `needs the lead`, and why. CI
  runs it on every pull request and in the merge queue, against what the change
  merges into. `DURE_STORE_STEPS_BASE` names another commit to compare with.
- Every older store opens with this build, each row as it was. Each store
  keeps sample rows in `store-rows.sql` beside its crate, in the sections of
  its list: under a step, a row for each table the step makes and a value
  other than its default for each column it adds. A step that rewrites rows
  from before it says under it what they hold after it
  (`-- sets table.column = value`, maybe `where table.column = value`, or on
  another table `where other.column = value and other.key = table.key`), and
  one that takes a table or a column away says so (`-- drops table`,
  `-- drops table.column`). The `old_stores` tests build the store at every
  older version from the steps and these rows, open it and name each value
  that doesn't read back as it was or as a later step says, each table or
  column without a sample at the last version the store has it, what a step
  says it does and doesn't, and a step the rows can't pass, such as a column
  they can't fill or a CHECK they fail. A step that checks whether a table
  has a column (`table_column_exists`) also opens a store where the check
  finds otherwise: one without the column, or with it as the step adds it.
- A sample of a column holding JSON, or a name such as a state or a key, is
  what the app writes there, and every older store's value, once this build
  opened the store, is read with the type this build reads that column with.
  Each store lists those types in `old_stores/stored_json.rs` beside its test;
  a column it doesn't list is refused if it holds a JSON object or array, or,
  in the app store, if its name ends in `_json`. A type that can no longer
  read what was stored, such as one with a new field it requires without a
  default, fails from the first version that stored it.
- The sample rows of a step on main never change either: the stores main made
  hold them. `pnpm store:check` refuses a change to them. New rows, and what a
  new step does to older ones, go under the new step.
- Two changes that take one number both add to the end of the list, so the
  merge queue can't merge the second. Once its author merges main, the check
  names the number its step takes instead.

## Branches and releases

Dure follows [GitHub flow](https://docs.github.com/en/get-started/using-github/github-flow):
create a short-lived topic branch from `main`, submit a pull request against
`main`, and address review feedback before merging. Use a descriptive branch name
such as `docs/build-guide`, `fix/terminal-resize` or `feat/session-search` for the
files available in the repository. These prefixes are naming suggestions.

Keep each pull request focused on one change. Open a draft pull request when you
want feedback before the work is ready. Multiple commits during review are fine;
maintainers squash the change when merging. After merging, start the
next change from the updated `main`. Merged branches in this repository are
deleted automatically; remove the completed topic branch from your fork too.

Maintainers manage version bumps, release branches, tags and publication. Include
release changes in an ordinary contribution only when a maintainer requests them.
The [official macOS release guide](docs/maintainers/releasing.md) covers protected
signing, exact-source builds, compatibility feeds and publication recovery.

### Pull request titles

Title a pull request `type(scope): what changes, as a sentence (#issue)`, for
example `fix(terminal): a resized pane keeps its scrollback (#123)`. The type is
`feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `build`, `ci` or `chore`, and
the scope names the area you changed. The squash commit on `main` takes this
title; maintainers may edit it when they merge.

## Checks and review

The public workflow runs the same source checks available locally:

```sh
pnpm verify:frontend
pnpm test:scripts
pnpm verify:push:mobile-web
pnpm hub-protocol:verify
pnpm hub-client:verify
pnpm team-qa:verify
pnpm app:verify
pnpm verify:push:rust-linux   # on Linux
pnpm verify:push:hmux-core    # on a Mac with Apple silicon
```

`verify:frontend` checks the dependency installation, [architecture
fitness](#architecture-fitness), design token coverage, types, lint, dependency
graph and unused code, runs frontend tests and builds the web UI; CI splits the
frontend tests across three shards.
`test:scripts` parses every script module and runs the script and CLI fixture
suites with the repository's existing project boundaries; CI runs the slowest files
(`SLOW_SCRIPT_TEST_PATHS`) in a job beside the others, and the files whose project
requires an invocation of their own in a few more jobs: there each file runs by
itself, one after the other, in an empty home, and the job's summary names the
files and tests that failed. `verify:push:hmux-core`
formats, tests and lints the Hmux workspace, including the exact-pin Ghostty
terminal core, and lints the core-free `hmux-host` build that the desktop app
and the CLI link. It also lints the Windows Hmux runtime for
`x86_64-pc-windows-msvc`, with the Ghostty core but not its C shim, which needs
the Windows SDK. CI runs every Hmux crate's tests on Linux, those that link the
terminal core as `x86_64-unknown-linux-musl` programs; a Mac runs the tests of
the code that differs on macOS, the test guardian's fault matrix and the lints;
`Rust lints on Linux` formats and lints for Linux and Windows, the desktop
app for macOS too, and `hmux-client` as the phone builds it for iOS
(`pnpm hmux:mobile`). `app:verify`
checks the generated extension contracts and formats, lints and tests the
`crates/dure-app` workspace and its provider driver; CI runs the lints
and the tests side by side. It builds the workspace, both parts of the control
plane library and the other control plane test programs, then runs them in [slices](docs/maintainers/ci.md#app-core-tests). A test that starts a real backend, or measures
its size, runs with `--profile dev`, which optimizes the backend as `cargo build`
does; a plain `cargo test` leaves it unoptimized and much larger.
`verify:push:desktop` stages the Hmux runtime sidecar, then tests and lints the
desktop crate in `src-tauri`; CI tests it on a Mac with stand-ins for the Hmux
programs and lints it on Linux. `verify:push:hmux-core` and `verify:push:desktop`
build the Ghostty core, so they need a Mac with Apple silicon.
`verify:push:rust-linux` runs the part of them that needs no Mac on Linux,
with the same script as the job `Rust lints on Linux`: it formats and lints the
Hmux workspace, with the Ghostty core's Rust code but without building the core,
lints the desktop crate, also for macOS when the `aarch64-apple-darwin` target is
installed, lints the Windows Hmux runtime and file writer when the
`x86_64-pc-windows-msvc` target is installed, and lints `hmux-client` as the
phone builds it when the `aarch64-apple-ios` target is installed. It needs the
libraries that
`pnpm app:linux:doctor` checks. None of these commands proves a native app or live
provider workflow works. For Rust, terminal or process-lifecycle changes, also
include the relevant crate checks and native smoke evidence. Runtime QA must use
disposable HOME, DURE_HOME and a unique HMUX_DISCOVERY_ROOT through the existing
[QA runners](scripts/qa/README.md), which also say which smoke fits a change and
what it needs. A separate app channel alone does not isolate runtime data.

Behavior changes need tests that exercise the actual behavior. For a visible UI
change, include before/after images or a short video and describe the interaction
checks. Light and dark captures from [`pnpm ui:capture`](#frontend-in-a-browser)
are accepted; maintainers take native app captures when a change needs them.
Cosmetic text or styling changes do not need a new regression test.

CI also checks whitespace and local documentation links. To run the link check with
[lychee](https://github.com/lycheeverse/lychee), use:

```sh
lychee --offline --include-fragments --no-progress '*.md' 'docs/readme/*.md' '.github/**/*.md'
```

Documentation-only changes run change classification and documentation checks;
code suites are skipped. Every code change runs the frontend, script, mobile web
and dependency advisory checks, and each Rust job only when the change affects
its code. A pull request runs no macOS checks unless it has the label
`ci: macos`; its merge queue entry runs them, as the next paragraph says.
[How the public checks run](docs/maintainers/ci.md) has the rules, the line for
hosted macOS runners, the Windows installer and what runs on pushes to `main`.

`pnpm gate:scope` names the suites your change selects. This table says which
job of the public checks runs each suite, where that job runs for your pull
request, and what to write in it. A pull request from a fork runs these jobs;
when your account is new to GitHub and nothing of yours is merged here yet, they
first wait for a maintainer's approval ([step 6](#your-first-pull-request)). A
maintainer's, from a branch of this repository, runs only the first two rows:
its Rust jobs run in the merge queue and on `main`, unless it has the label
`ci: macos`.

| Suites `pnpm gate:scope` lists | Job of the public checks | On your pull request | Say in the pull request |
| --- | --- | --- | --- |
| None | Documentation checks | Runs | That you previewed the Markdown |
| `verify:push:frontend`, `verify:push:all-js:checks`, `verify:push:design-coverage`, `verify:push:tooling`, `verify:push:qa-tooling`, `verify:push:script-tests`, `verify:push:mobile-web` | Store steps, Frontend checks, Script checks, Mobile web checks, Dependency advisories | Runs | The commands you ran |
| `verify:push:app-core` | App core checks | Runs when you change the app core or the CLI; for another change the lints run, and the tests [after the merge](#what-runs-after-the-merge) | The commands you ran |
| `verify:push:relay` | Relay checks | Runs | The commands you ran |
| `verify:push:hub-protocol`, `verify:push:hub-client`, `verify:push:team-qa` | Shared protocol | Runs on Linux and Windows; on macOS in the merge queue | The commands you ran |
| `verify:push:mobile-rust` | Phone Rust checks | Runs on Linux; on macOS in the merge queue | The commands you ran |
| `verify:push:hmux-core`, `verify:push:terminal-state-protocol`, `verify:push:hmux-mobile-compat` | Hmux checks, Hmux tests on Linux, Rust lints on Linux | The lints run; the Hmux checks and the Hmux tests on Linux run in the merge queue when you change Hmux, otherwise [after the merge](#what-runs-after-the-merge) | The commit `pnpm verify:push:hmux-core` passed on; without a Mac, that `pnpm verify:push:rust-linux` passed |
| `verify:push:desktop` | Desktop checks, Windows checks, Rust lints on Linux | The lints and the Windows checks run; the desktop checks run in the merge queue when you change the desktop app, otherwise [after the merge](#what-runs-after-the-merge) | The commit `pnpm verify:push:desktop` passed on; without a Mac, that `pnpm verify:push:rust-linux` passed |
| `verify:push:sampler` | Sampler checks, Desktop checks, Rust lints on Linux | The sampler checks and the lints run; the desktop checks, which also test the sampler on macOS, run in the merge queue | The commands you ran |
| `verify:push:process`, `verify:push:feedback`, `verify:push:tooling:syntax`, `verify:push:qa-tooling:syntax` | None | Don't run | That you ran them, or that you couldn't |

Every code change also runs the jobs of the second row. They leave out parts
of some suites. `verify:push:tooling` and `verify:push:qa-tooling` start with
`verify:push:tooling:syntax` and `verify:push:qa-tooling:syntax`, the syntax
checks of the media capture tools and of the QA shell and Python scripts. The
Hmux checks test the terminal state protocol crates with the repository's
toolchain, but not with the Rust 1.85.0 of
`verify:push:terminal-state-protocol`, whose checks of the generated code and
the schema they also leave out. When `pnpm gate:scope` lists one of these
suites, run it yourself and say so.

<a id="what-runs-after-the-merge"></a>
**What runs after the merge.** The tests of app core, Hmux and the desktop app
take longer than every change should wait. A change waits for those that cover its
files: a change to `crates/dure-app/` or the `dure` CLI waits for the tests of app
core, one to `hmux/` for those of Hmux, one to `src-tauri/` for those of the desktop
app. When it only reaches a part through a dependency or a shared file, such as
`package.json`, that part's lints run before the merge and its tests on `main` after
it. When a test fails there, an issue opens, and the author of the change that broke
it fixes or reverts it before anything else.

A pull request leaves its macOS checks to the merge queue: the Hmux and desktop
jobs it waits for, the desktop job's tests of the process sampler and the macOS
parts of the shared-protocol and phone Rust jobs run on its queue entry, on
the commit the queue then puts on `main`. Its page then shows the check
`macOS checks run in the merge queue`. The job `Rust lints on Linux` runs their
formatting check and lints without a Mac, the desktop app's for macOS too. Only
Hmux's code that just macOS builds, or that links the Ghostty core, is left to
the Hmux checks; `pnpm verify:push:rust-linux` runs the same
script in a checkout. It also reports what only Linux sees: mark code
that only macOS uses with
`#[cfg_attr(not(target_os = "macos"), allow(dead_code))]`, and an import for it
with `#[cfg(target_os = "macos")]`. Every pull request leaves its macOS checks
to the queue, also one that changes code only macOS builds: its queue entry
runs them before it reaches `main`, so they run once instead of on the pull
request and again in the queue. When a change is particular to macOS and you
need that signal before queueing:

- From a fork, ask in a comment on the pull request.
- With write access, set the label `ci: macos`. Runs read it when they start,
  so it counts for the next push; to apply it to the current run, choose
  **Re-run all jobs**, because a rerun of the failed jobs keeps the run's plan.
  On a branch of this repository,
  `gh workflow run public-repository.yml --ref <branch>` runs every check on
  the branch instead.

**Run the local gate on a Mac before a change in `src-tauri` or `hmux` is
queued.** A failure in the queue takes the pull request out and starts the checks
of everything behind it again.

```sh
nice -n 10 pnpm verify:push:desktop    # src-tauri
nice -n 10 pnpm verify:push:hmux-core  # hmux
```

Say in the pull request's text which of them passed, and on which commit.
Without a Mac, run `pnpm verify:push:rust-linux` on Linux instead and say so:
its queue entry runs the Mac checks. When the change is particular to macOS, a
maintainer sets the label `ci: macos` and reruns all jobs of the pull request's
runs.

The required `Public repository checks` result requires successful
classification and documentation checks, plus every selected frontend, script,
mobile web, dependency advisory, Linux lint, shared-protocol, phone Rust,
Windows compile, sampler, Hmux, app core, desktop and relay check. A failed
classification or an unexpectedly skipped, failed or cancelled required job
cannot pass this result. A newer update to the same pull request cancels its
older run, and that cancelled run fails this result.
[Pending or red checks](#pending-or-red-checks) says what to do when it waits
or fails.

The label `ci: urgent` marks a fix that a release or the team waits for. **Only
a maintainer sets it.** Write access is enough to set a label, so this is a
rule, not a permission: contributors and agents who work on a pull request ask
for it and don't set it themselves. The label changes nothing in CI by itself.
A maintainer puts the pull request next in the merge queue with
`node scripts/enqueue-pull-request.mjs <number> --next`.

Contributors submit changes to `main` through pull requests. Merging requires
passing checks and resolved review conversations.
Approving reviews are optional, including code-owner and latest-push approvals.
Only people with write, maintain or admin access can merge pull requests; making
reviews optional does not grant repository access. Maintainers squash pull
requests when merging; the ruleset blocks force pushes and deletion of `main`.
See the [active repository rules](https://github.com/hebbianai/dure/rules) for the
enforced settings.

Pull requests reach `main` through GitHub's merge queue. Once the checks pass, a
maintainer chooses **Merge when ready** or runs
`node scripts/enqueue-pull-request.mjs <number>`, which waits until the pull
request is merged or comes back with the reason. The queue runs the required
checks again on the pull request combined with the latest `main` and the entries
ahead of it, then puts exactly that commit on `main`. So a branch that is only
behind `main` needs no update; merge `main` into it when it conflicts, or when
the queue gives it back because the combination failed. If the entry still
conflicts with `main` a minute after the script first sees it, the script takes it
out instead of leaving it until the queue reaches it, so the entries behind it are
checked again sooner. Every entry must pass by itself, because each run checks
only what its own pull request changed.

**Nothing merges around the queue, a maintainer's own fixes included.** A merge
around it starts the checks of every entry being checked again: on 2026-12-21,
12 such merges cost the entries behind them 444 minutes (#2866). An urgent fix
goes in with `node scripts/enqueue-pull-request.mjs <number> --next`, in front of
the entries that wait and behind those being checked, also while `main` is red:
it stands at the head and passes there. The one exception is GitHub's queue itself
being down. Then a maintainer merges directly and says why on #2866.

Contributors remain responsible for everything they submit, including work
prepared with AI tools. Check the diff, verify claims, and describe any testing
limits. Maintainers may request a smaller scope or further evidence before
accepting a change.

### Architecture fitness

`pnpm architecture:check`, part of `verify:frontend`, holds the code to the
committed [baseline](scripts/architecture-fitness-baseline.json), which only
shrinks. When a change removes debt the baseline lists, run
`pnpm architecture:ratchet` to drop the allowance it no longer needs.

Test titles in `src` and `mobile/src` are English. The baseline lists the test
files that still have Korean titles, with how many. A listed file may not gain
one, and any other test file may not have one. When you translate titles in a
listed file, run `pnpm architecture:ratchet`. When you move or split a listed
file, move its entry, or divide its count, to the new paths in the baseline.

A hand-written source file over 900 lines (`.ts`, `.tsx` or `.mjs` under `src`,
`mobile/src`, `scripts` or `cli`, tests excluded) is debt the baseline lists,
and a change may not add lines to it. The check counts one more line than
`wc -l`, so a file that `wc -l` puts at 900 is already over. Move what the
change adds into a module of its own instead:

- a `dure` command goes in `cli/lib/<name>-command.mjs`, as
  `cli/lib/send-command.mjs` does, not in `cli/dure.mjs`;
- a phone view or flow goes in its own `mobile/src/<name>.ts`, as
  `mobile/src/censusView.ts` does, not in `mobile/src/app.ts`;
- anything else goes in a module beside the code that calls it.

CI compares the line counts with the commit the pull request is based on.
Locally, the check compares them with the commit where your branch left the
`main` of the remote whose URL is `hebbianai/dure`, and otherwise with
`origin/main`. In a clone of a fork, add that remote once, as the
[repository map](#repository-map) shows, and fetch it now and then, so the
local check matches CI.

The check prints the commit it compared with. To compare with another commit,
set `DURE_ARCHITECTURE_BASE_SHA` to its SHA or to a ref such as `upstream/main`;
an empty value skips the comparison.

## Terms used in this guide

| Term | Meaning |
| --- | --- |
| Hmux | Dure's session runtime, in [hmux/](hmux/). |
| Host | A computer that runs Dure sessions, and the Hmux process there that owns their processes and terminal state. The app, the CLI and the phone attach to it; closing a view does not stop those processes. |
| Control plane | The Dure backend in [crates/dure-app/control-plane/](crates/dure-app/control-plane/). The app and the CLI ask it to start agents, and it keeps their conversations, messages and runs. |
| App channel | The identity a copy of the desktop app runs under: the installed app, or one development channel per checkout. A channel has its own app identity but shares Dure data unless `DURE_HOME` points elsewhere. |
| Ghostty proof | The pinned terminal core that Hmux and the desktop app link, built from hash-checked inputs and recorded in a receipt. An Apple Silicon Mac prepares it for every target, and a Linux x86_64 computer the one its Hmux tests link. |
| Supply | The native pieces an Apple Silicon Mac prepares for a Windows or Linux desktop build, such as the Hmux sidecars and the Ghostty proof, with a receipt and digests that the build checks. |
| Admission | The disk-space check a build passes before it starts. It reserves space for the build and refuses when too little is free; `pnpm disk:status` shows the reservations. |
| Merge queue | GitHub's queue that checks a pull request on top of the latest `main` and the entries ahead of it before merging it. |

## Licensing

Submit only work you have the right to contribute under the project's
[Apache License, Version 2.0 (Apache-2.0)](LICENSE). Contributions are accepted
under those terms, as section 5 of the license describes. Preserve third-party
licenses and identify the source and license of any material you add.

The first-party license changed from MIT to GPL-3.0-only in
[the first licensing transition](https://github.com/hebbianai/dure/issues/27)
and from GPL-3.0-only to Apache-2.0 in
[the second](https://github.com/hebbianai/dure/issues/199). Copies already
released under MIT or GPL-3.0-only retain their original terms. When
redistributing, keep the license text, copyright notices and [NOTICE](NOTICE)
as Apache-2.0 requires.

See the [open-source boundary](README.md#open-source-boundary) for the scope of
this repository and [TRADEMARK.md](TRADEMARK.md) for project branding and official
builds. Independent builds and forks remain permitted under the source licenses;
identify their publisher clearly when distributing them.
