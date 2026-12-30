# QA runners

These scripts check what unit tests cannot: they start Hmux, the desktop app,
a provider CLI or an SSH server in a throwaway environment and drive it. Most
are package scripts, run from the repository root.
To list them all, search [package.json](../../package.json) for `scripts/qa/`.
[Checks and review](../../CONTRIBUTING.md#checks-and-review) says when a change
needs native evidence. This page says which smoke to run, where it runs and
what it needs.

## How a runner keeps your own Dure out of it

Never point a smoke at the Dure you use: an app channel alone does not keep
the data apart. The shared runners give every run its own roots:

- **The app runner**, [lib/tauri-app-runner.sh](lib/tauri-app-runner.sh), needs
  a Mac with Apple silicon. It builds Hmux and a debug app, then starts the app in a new
  temporary root with `HOME`, `DURE_HOME`, `HMUX_DISCOVERY_ROOT` and
  `HMUX_INSTALL_ROOT` inside it, and a WebView data store of its own. The app
  channel is `stable` unless `DURE_QA_APP_CHANNEL` names one; without it,
  `DURE_QA_UNIQUE_APP_CHANNEL=1` gives the run a channel nobody else uses.
  With `DURE_QA_LAYER=background` the run fails if the QA app takes the
  foreground; without a layer the run is a focus smoke (below). A failed run
  leaves redacted evidence under `artifacts/qa`.
- **The Hmux test guardian**, [run-hmux-tests.mjs](../run-hmux-tests.mjs), runs
  on macOS and Linux. It runs its command in a new state root with
  `HMUX_DISCOVERY_ROOT`, `TMPDIR` and `ZDOTDIR` inside it. It keeps `HOME` so
  Cargo and rustup still work; a smoke that starts Dure under it gives Dure its
  own `HOME` and `DURE_HOME`, in that root or a temporary root of its own.
  `pnpm test:hmux-remote-github` keeps your `HOME` to use your `gh` sign-in. On
  Linux the guardian needs python3 to watch its processes. On a Mac with Apple
  silicon it also prepares the Ghostty VT proof that Hmux links.
- **Build storage**, [run-with-build-storage.mjs](../run-with-build-storage.mjs),
  reserves a smoke's disk budget against the space other running builds have
  reserved, and refuses with the shortfall when too little is free; see the
  build budget in
  [CONTRIBUTING.md](../../CONTRIBUTING.md#build-and-install-a-local-app).
- **Focus smokes**, through
  [lib/hmux-exclusive-focus-runner.sh](lib/hmux-exclusive-focus-runner.sh), take
  the real keyboard focus. They skip, and exit 0, unless
  `HEBBIAN_QA_ALLOW_FOCUS_STEAL=1` is set, the keyboard and mouse have been
  idle for 15 seconds (`HEBBIAN_QA_EXCLUSIVE_MIN_IDLE_MS`) and no other focus
  smoke holds the focus lock. `HEBBIAN_QA_REQUIRE_EXECUTION=1` turns a skip into a
  failure. Run them only on a Mac nobody is using.
- **Fake providers**, in [fake-provider/](fake-provider/), are `claude` and
  `codex` stand-ins that draw a provider's screen from scripted scenarios, so a
  smoke that uses them needs no provider account. Those smokes set them up
  themselves, except the Linux package smoke's agent step, which needs the
  fake `claude` first on `PATH`.

Stop only the processes you started, by the process or process-group ID you
recorded. The runners do the same for theirs.

## Reclaim native QA WebKit stores on macOS

On macOS, WebKit uses the account's Library even when the runner or app has
a temporary `HOME`. Before launch the app runner records each identifier in
`~/Library/Application Support/Dure QA/WebKit/`. This private directory
(mode 700) holds the latest 1,024 identifier files (mode 600), including the
extra identifiers used by the storage restart smoke. The runner waits for
verified process exit before removing its own store and matching caches on
success, failure or interruption. It allows up to three seconds for WebKit's
networking process to release open files.

To review leftovers after a crash or an inconclusive check, run the first
command. Run the second to recheck and remove eligible directories.

```sh
pnpm qa:webkit:gc
pnpm qa:webkit:gc --apply
```

The plan lists paths relative to the Library. It checks UUID directories under
`WebKit/dure/WebsiteDataStore` and the storage smoke's native fixture, plus
matching per-UUID WebKit directories under `Caches/<app>`. It skips default
and shared directories, installed and development bundle IDs, and live
runners. The onboarding launcher uses a development instance so its journal
survives restarts.

An unrecorded store needs at least one known origin and at least seven days
since the newest file write across the store and all of its paired caches
(checked again after claiming, before removal; recorded stores need no wait).
All recognized LocalStorage and IndexedDB names and WebKit `origin` records,
including both origins in a binary record, must resolve to `127.0.0.1`,
`localhost` or `[::1]`.
An unrecorded cache alone is insufficient. Symlinks, ambiguous origins, an
open file in either directory or an inconclusive `lsof` check preserve the
pair. The command scans the live open-file table once for planning and
rechecks isolated directories in small batches before deletion. Applying a
plan also needs Python 3 for the shared directory removal helper.

If removal is interrupted, the next preview includes recoverable directories
from `~/Library/.dure-reclaim`. Run `pnpm qa:webkit:gc --apply` to recheck
and finish them. A failed removal leaves other groups eligible and sets a
nonzero exit status. Run `pnpm qa:webkit:gc --help` for the command options.

For fixtures, supply absolute physical directories outside the checkout with
`--library DIR --registry DIR` or set `DURE_QA_WEBKIT_LIBRARY` and
`DURE_QA_WEBKIT_REGISTRY` for both the runner and the command. The registry
defaults to the private directory above inside the selected Library.

## Native WebKit evidence on a hosted Mac

For a background smoke that needs a real WebView, start on a disposable
`macos-15` runner. The [Work card run](https://github.com/hebbianai/dure/actions/runs/51757909677)
took **34 minutes** from dispatch to completion, including about 28 minutes
in the smoke. The wait for a Mac and build time vary.

1. In a separate checkout, start a **throwaway branch** at the app commit
   under test. Keep the smoke, client and any home setup under `scripts/qa/`.
   Use [the tested harness](https://github.com/hebbianai/dure/compare/d7de19dfe5d1782396359e30561152fdb702433e...200e23edf15e72ce592abd911b596af59a784f15)
   as an example. Record the app and harness commits separately.
2. Use the app runner above with `DURE_QA_LAYER=background` and
   `DURE_QA_UNIQUE_APP_CHANNEL=1`. On the disposable display, set
   `visible: true`, `focus: false` and `focusable: false` in the window plan.
   A hidden window can stop drawing. Have the page report each stage through
   `qaLog`. Wait for the rendered state with [waitForQaLogReceipt](lib/qa-log-receipt.mjs),
   then [capture only the app window](lib/app-window-capture.mjs) before
   telling the page to advance. Allow for dependency reloads on a cold start.
3. On that branch only, adapt the [manual workflow](https://github.com/hebbianai/dure/blob/200e23edf15e72ce592abd911b596af59a784f15/.github/workflows/public-repository.yml)
   at the same path. Keep the hosted Mac turn, read-only permissions, pinned
   toolchain setup, runtime staging under storage admission and
   `node scripts/stage-mobile-runtime.mjs`. For a cold app build, carry over
   the harness change to `wait_for_app_ready` in `lib/tauri-app-runner.sh`
   on that branch. It raises the limit from 6,000 to 18,000 waits of 0.1 s
   (about 30 minutes). The job timeout is separate. Match the smoke path
   check, result script and artifact name to your smoke. Commit and push
   that branch without a PR.
4. With dispatch access, run the following from the pushed checkout. These
   names match the example. The workflow checks out the full `commit` input.

   ```sh
   gh workflow run public-repository.yml --ref "$(git branch --show-current)" \
     -f commit="$(git rev-parse HEAD)" -f smoke=scripts/qa/card-smoke.sh
   gh run list --workflow public-repository.yml --commit "$(git rev-parse HEAD)"
   # Use the run ID from that list and an empty directory outside the checkout.
   gh run download RUN_ID -n qa-3855 -D /path/to/empty-directory
   ```

Job logs and artifacts are public. Use synthetic input. Keep the runner's
output private on the machine, including failure logs. Before cleanup,
write only reviewed counts, flags and fixture PNGs to `QA_KEEP_DIR`.
Check the marker result and look at each image. Download within one day,
then retire the artifact and temporary branch. Never merge the harness.

The run checks rendering and the interactions the client actually exercises.
The Work fixture uses a simulated backend. It cannot prove delivery to a real
command, behavior on a signed release, physical input or foreground focus.

## Which smoke for which change

"Apple silicon" below means the command builds Hmux with the Ghostty terminal
core for macOS, so it needs a Mac with Apple silicon: elsewhere the step that
prepares the core's proof stops and says so (see
[without a Mac with Apple silicon](../../CONTRIBUTING.md#without-a-mac-with-apple-silicon)).
Single Hmux crates can be
[tested on Linux x86_64](../../CONTRIBUTING.md#hmux-tests-on-linux).
Every smoke through the app runner builds it.

| Change | Package scripts | Runs on | Needs |
| --- | --- | --- | --- |
| Terminal and Hmux runtime | `pnpm hmux:test`, `pnpm test:hmux-managed-input` | Apple silicon | |
| | `pnpm test:hmux-client-environment` | Apple silicon, or Linux x86_64 with `CARGO_BUILD_TARGET=x86_64-unknown-linux-musl` | Rust |
| | `pnpm test:hmux-legacy-kill`, `pnpm test:hmux-upgrade`, `pnpm test:hmux-legacy-restore` | Apple silicon | Rust; python3 for the first |
| Sessions, managed agents, recovery | `pnpm test:hmux-resume-all`, `pnpm test:hmux-run-rehost`, `pnpm test:hmux-native-close`, `pnpm test:hmux-conversation-resume`, `pnpm test:hmux-runtime-transition`, `pnpm test:hmux-native-account-recovery`, `pnpm test:hmux-at-rest`, `pnpm test:hmux-shared-conversations` | Apple silicon | nothing more: a scripted stand-in plays the provider |
| | `pnpm test:hmux-on-demand`: every test marked `#[ignore]` of the backend's libraries, Claude's driver and the SSH route, new ones included, but the few that [`on-demand-backend-tests.mjs`](lib/on-demand-backend-tests.mjs) names with the reason. Then the tests of Claude's driver that need the built relay, `pnpm test:hmux-antigravity`, `pnpm test:hmux-opencode` and `pnpm test:hmux-pi`. The nightly full verification of main runs it | Linux x86_64 | Rust; OpenSSH `sshd`, which it starts on 127.0.0.1; network for Claude Code, agy, OpenCode and Pi |
| | `pnpm test:account-switch-acceptance <backend bundle> [case...]`: an agent with a task, a background job and an unread message is switched to another account and must finish its task, Claude and Codex, terminal and Chat; for Claude also with the old account at its usage limit when the job ends; one line per case | Linux; macOS untested | a release's `Dure_backend_*.tar.gz`; `claude` and `codex` on `PATH` (or `DURE_QA_CLAUDE_BIN`, `DURE_QA_CODEX_BIN`), and, for a run without network, the Claude chat runtime the bundle pins in `DURE_QA_CLAUDE_CHAT_RUNTIME`; stand-in models, so no sign-in. Run it in a disposable container: `scripts/qa/account-switch-acceptance-container.sh <bundle> <new folder>` needs only Docker, installs the newest providers and the runtime, then runs the cases without network. The Account switch acceptance workflow runs that for each release and comments on #2675 when a line changes |
| | `pnpm test:chat-restart <backend bundle>`: the backend is killed, then the processes of two of three Claude Chats, and the next backend starts: the ended Chat nothing waits for stays ended and answers the next message, the one with a prompt it scheduled comes back and runs it, and the running one is kept; then every process of the home is killed, as when the computer restarts, and only the Chat with the scheduled prompt comes back by itself | Linux | as `pnpm test:account-switch-acceptance`, Claude only; `DURE_QA_RUN=chat-restart-smoke.mjs` runs it through that run's container script |
| | `pnpm test:lost-connection <backend bundle> [case...]`: the connection breaks in the middle of an agent's answer and stays lost for a while; the agent must go on by itself once its provider answers again, told once, with its task not sent again and its manager told of no failure; Claude and Codex, terminal and Chat | Linux | as `pnpm test:account-switch-acceptance`; `DURE_QA_RUN=lost-connection-smoke.mjs` runs it through that run's container script |
| | `pnpm test:account-switch-records <application-state.sqlite3> [days]`: the account switches one backend ran in the last days (7 when left out), from its own records: switches by kind of agent and final state, the time from request to result, each switch that didn't commit with the reason its record holds, and whether a Chat finished a turn on its new account. The output names no agent, account, path or message text, so it can be posted as it is | macOS or Linux | Node only. It opens the store read-only (`mode=ro`), so a running backend's store works, such as `~/.dure/backend/application-state.sqlite3` on a desktop |
| | `pnpm test:hmux-create-runtime-compatibility`, `pnpm test:hmux-managed-create-timing` | Apple silicon | |
| | `pnpm test:hmux-retired-routing` | Apple silicon | Rust |
| | `pnpm test:hmux-recovery-admission`, `pnpm test:hmux-managed-successor-adoption`, `pnpm test:hmux-agent-removal`, `pnpm test:hmux-managed-rehost-sync`, `pnpm test:app-e2e` | Apple silicon, app runner | nothing more: a fake or stub provider is included |
| Providers | `pnpm test:gemini-hooks`, `pnpm test:qwen-hooks`, `pnpm test:openclaude-hooks`, `pnpm test:antigravity-hooks`, `pnpm test:opencode-plugin`, `pnpm test:hmux-claude-hook-identity` | macOS or Linux | Node; python3 for the last |
| | `pnpm test:hmux-claude-approval-dialogs` | Apple silicon or Linux x86_64 | python3, Rust and `claude` on `PATH`; it answers a local stand-in for the Messages API, so no sign-in. It also checks that Claude takes answers to its questions from a hook, in default and bypass mode; naming only those cases (`one-choice`, …) needs no Rust |
| | `pnpm test:codex-permission-settings` | macOS or Linux | `codex` on `PATH`; it starts the real app-server in a disposable home with a stand-in model, so no sign-in |
| | `pnpm test:codex-turn-settings` | macOS or Linux | `codex` on `PATH`; it asks the real app-server, in a disposable home with a stand-in model, whether a Chat takes a model and effort from its next turn and confirms them |
| | `pnpm test:claude-turn-settings` | macOS or Linux | `claude` on `PATH` and Claude driver deps (`pnpm --dir crates/dure-app/control-plane/provider-drivers/claude install --frozen-lockfile --ignore-scripts`); it asks the real Claude Code, in a disposable home with a stand-in model, whether a Chat takes model and effort picks in place (between turns and mid-turn) without modifying `settings.json` and records them in its transcript |
| | `pnpm test:hmux-claude-project-move`: a Claude Terminal conversation moves to another project, and only when Claude runs neither it nor a copy of it in its background | Linux; macOS untested | `claude` 2.1.285 or later on `PATH`, and Hmux and backend programs you built, in `DURE_QA_HMUX_BIN`, `DURE_QA_HMUX_RUNTIME` and `DURE_QA_CONTROL_PLANE_BIN`; stand-in login and model, so no sign-in |
| | `pnpm test:hmux-claude-unattended-start`: with Code Mode on, a Claude agent that another agent, a schedule or a script starts asks nobody about it, and one that a person starts at a terminal asks until the account said yes | Linux; macOS untested | as `pnpm test:hmux-claude-project-move`, with `claude` 2.1.358 or later |
| | `pnpm test:hmux-managed-claude-hook` | Apple silicon, app runner | `claude` on `PATH`, or `DURE_QA_CLAUDE_BIN` |
| | `pnpm test:hmux-antigravity`, `pnpm test:hmux-opencode`, `pnpm test:hmux-pi`: every test named `live_antigravity…`, `live_opencode…` or `live_pi…`, with the provider's own program and a stand-in model, so no sign-in | macOS or Linux | Rust, a Hmux runtime you built in `DURE_QA_HMUX_RUNTIME`, and network for the provider's pinned release, or that release in `DURE_QA_AGY_BIN`, `DURE_QA_OPENCODE_BIN` or `DURE_QA_PI_BIN`. It builds the backend, but not what `DURE_QA_CONTROL_PLANE_BIN` or `DURE_QA_CONTROL_PLANE_TEST_BINARY` names |
| | `pnpm test:hmux-qwen` | macOS or Linux | set `DURE_QA_HMUX_RUNTIME`, `DURE_QA_HMUX_BIN` and `DURE_QA_QWEN_BIN` to the built runtime, Hmux CLI and Qwen Code 0.33.1. For the 0.24.0 compatibility run, also set `DURE_QA_QWEN_VERSION=0.24.0`. The model server runs locally. |
| | `pnpm test:hmux-gemini`, `pnpm test:hmux-openclaude`, `pnpm test:hmux-opencode-activity`, `pnpm test:hmux-kilo-activity` | macOS; Linux untested | the provider CLI at a version the script accepts, in `DURE_QA_<PROVIDER>_BIN`, and Hmux programs you built, in `DURE_QA_HMUX_RUNTIME` and, where the script reads it, `DURE_QA_HMUX_BIN` |
| | `node scripts/qa/antigravity-background-work-smoke.mjs --bin DIR [--agy FILE]`: drives the real `agy` CLI against a local stand-in Gemini server (no sign-in) and checks that a turn ending beside a running background command reports `background_work: true`, refuses a quiescence-fenced stop, and wakes on a message; that an idle turn does the same; and that an idle agent goes to rest and wakes with its conversation intact both after a turn and after a resume before its first turn while unsent draft text keeps it awake | macOS; Linux untested | `agy` on `PATH` (or `--agy`), and `dure-control-plane`, `hmux` and `hmux-runtime` in `--bin` |
| | `pnpm test:hmux-session-conversion` | Apple silicon, app runner | signed-in `codex` and `claude`, and a Codex home with test-account credentials in `HEBBIAN_QA_REAL_CODEX_HOME` |
| SSH and remote | `pnpm test:hmux-ssh-registration` | Apple silicon, app runner | the system `sshd`, which it starts on 127.0.0.1 |
| | `pnpm test:ssh-pool-sftp` | Apple silicon | OpenSSH `sshd` and `sftp-server` |
| | `pnpm test:backend-install-check` | macOS or Linux; on Linux it reads the release's package from GitHub | OpenSSH `sshd`, which it starts on 127.0.0.1 |
| | `pnpm test:backend-remove-plan` | macOS or Linux | OpenSSH `sshd`, which it starts on 127.0.0.1 |
| | `pnpm test:hmux-checkout-registration-ssh`, `pnpm test:hmux-checkout-lifecycle-ssh` | Apple silicon | Lima 1.2.1 |
| | `pnpm test:hmux-remote-github` | Apple silicon | a local `sshd`, and `gh` signed in on the desktop |
| App windows, focus and WebView | `pnpm test:hmux-window-background`, `pnpm test:hmux-webview-realm`, `pnpm test:webview-storage` | Apple silicon, app runner in the background | |
| | `pnpm test:saved-state-windows`: windows that save at the same moment lose nothing; run it before a release | any OS | Playwright's WebKit |
| | `pnpm test:hmux-window-focus`, `pnpm test:hmux-window-focus-handoff`, `pnpm test:hmux-focus-release-input`, `pnpm test:pane-focus-history`, `pnpm test:hmux-webview-recovery` | Apple silicon, focus smoke | an idle Mac and `HEBBIAN_QA_ALLOW_FOCUS_STEAL=1` |
| Spaces, panes and layout | `pnpm test:hmux-spaces-pane-move`, `pnpm test:program-status-spaces`, `pnpm test:desktop-tab-reorder`, `pnpm test:hmux-pane-app-restart` | Apple silicon, app runner | |
| | `pnpm test:pane-toolbar`, `pnpm ui:capture` | any OS | Playwright's Chromium |
| CLI | `pnpm test:dure-tui` | Apple silicon | Rust, python3 |
| | `pnpm test:cli-hmux-space-owner` | Apple silicon, app runner | |
| Mobile | `pnpm test:mobile-simulator` | Apple silicon, app runner | Xcode and its iOS Simulator |
| | `pnpm test:hmux-phone-hub-native`: the backend's phone hub serves a phone from real Hmux with no app running. A prompt needs the product Hmux runtime, which this command builds. The nightly full verification of main runs it | Apple silicon | Rust |
| | `pnpm test:mobile-android` | Apple silicon, app runner | a JDK and the Android SDK in `ANDROID_HOME` (default `~/Library/Android/sdk`) with build-tools 35.0.0, platform android-35, the emulator and the android-35 arm64-v8a Google Play system image; it creates its own emulator and adb server |
| Windows desktop | `pnpm app:windows:doctor`, `pnpm app:windows:verify` | Windows x86_64 | see [Windows and Linux desktop](../../CONTRIBUTING.md#windows-and-linux-desktop) |
| Linux desktop | `pnpm app:linux:doctor`, then `sh scripts/qa/linux-package-smoke.sh <AppImage or installed dure>` | Linux | a display (`xvfb-run -a`), `xdotool`, `setsid` and `jq`; with `DURE_LINUX_SMOKE_TERMINAL=1`, python3; with `DURE_LINUX_SMOKE_AGENT=1`, the fake `claude` first on `PATH` |
| Frontend performance | `pnpm perf:frontend`, `pnpm perf:desktop-stress` | any OS | Playwright's Chromium |
| Idle cost with hundreds of agents | `pnpm perf:heavy-agents` | Apple silicon, app runner in the background | nothing more: the QA stand-in plays Claude; `DURE_QA_SEED_*` sizes the seed (see the script) |

A smoke that cannot run says what it is missing, and most check their platform
first. A smoke's opening lines name the variables it reads.

## Without a Mac with Apple silicon

On Linux, run the smokes marked "macOS or Linux", "Linux" or "any OS". Try those
marked "Linux untested", and say in the pull request how they went. Run the
Linux package smoke on a package from the
[Linux package workflow](../../.github/workflows/linux-desktop.yml) or your own
build. On Windows, run
the doctor and `pnpm app:windows:verify` with a prepared supply; the Hmux test
guardian does not run there. The
[Windows desktop workflow](../../.github/workflows/windows-desktop.yml) and the
Linux package workflow build the app on hosted runners and start it, and you
can start them on your fork. The Windows one also uses a terminal, installs
the app again over it and uninstalls it with terminals open
(`windows-desktop-smoke.mjs`, on a hosted machine only).

In the pull request, list each smoke you ran with its host, commit and final
lines of output, and the workflow runs you started. Name the smokes the change
needs that you could not run, and why. A reviewer with a Mac runs those before
the merge. Say which evidence came from fixtures, a native app or a device.
