# Approval prompts on Linux · Dure #5158

Keep all five sentences. The test is whether **Dure can request a question without
changing a saved file or displacing a user's decision**. An Allow button on a
previously denied command is already a failure. No candidate passed. I counted
a mode saved in an existing conversation as a saved change. I separated that
from writes caused by choosing Always and from normal history, cache and log
activity. Every CLI creates files even in the controls.

| Program | Candidate | One start | Writes nothing | User allow wins | User deny wins | Asks on resume | Known since | Verdict |
|---|---|---|---|---|---|---|---|---|
| Goose 1.64.0 | `GOOSE_MODE=approve` | Yes for behavior | No, session mode and optional lasting grants | Shell yes, explicit Auto no | Shell yes | Yes | 1.0.18 source | keeps the sentence |
| Hermes 1.1.2 | No native ask-every-time switch | — | — | Saved policy only | Saved policy only | Default no | — | keeps the sentence |
| Kilo Code 7.11.3 | `KILO_PERMISSION` | Yes | No, migration and Always | No | No | Yes | 1.0.17 source, 1.0.19 PTY | keeps the sentence |
| OpenCode 1.19.6 / 2.6.7 / 2.7.0 | `OPENCODE_PERMISSION` / `OPENCODE_CONFIG_CONTENT` | 1 yes, 2 server lifetime | 1 no saved grant observed, 2 Always writes DB | No | No | Yes in new process or private server, unreliable on shared service | Permission parsed in 0.4.30, content in 0.6.4, v2 server by 2.0.0 | keeps the sentence |
| Pi 1.12.0 | No native switch | — | — | No built-in command policy | Same | Default no | — | keeps the sentence |

## What ran

The 227 retained cases use real Linux x86-64 programs in a 108 × 40 PTY.
There are 196 completed model turns, 22 stopped after Reject, eight setup
observations and one intentionally missing tool. Fresh HOME, DURE_HOME,
HMUX_DISCOVERY_ROOT, working directory and ephemeral 127.0.0.1 model per case.
No sign-in or real credential. The required API fields contain a fixed dummy
string. The model follows Dure's `scripts/qa/fixtures/chat-completions.mjs`
protocol with unique tool call IDs and tool-specific arguments. It asks for
`echo DURE_PROBE`, reading `note.txt`, then replacing BEFORE with AFTER. Goose
exposes shell and edit here, so its read is `cat note.txt`. Read precedes edit
to satisfy tools requiring a prior read. The model never executes a tool.

The fresh, no-initial-message and resume shapes come from
`crates/dure-app/provider-adapter/src/lib.rs:403-416,437-450,583-596,690-720,889-935`
and `managed_input.rs:72-86`. The extra Goose developer extension supplies the
tools. Pi uses the plain framed input path. No skip-permissions flags.
OpenCode 2 rejects the optional `--model` flag in a pilot. I used configured
models. Most 2.x tests add `--standalone` for isolation. The service cases
use Dure's normal background-service path.

* [runs.tsv](runs.tsv) gives one retained attempt per case. Read the ID as
  program, switch, prior rule, answer, start. `g h k o v n p` mean Goose,
  Hermes, Kilo, OpenCode 1.19.6, 2.6.7, 2.7.0 and Pi. Older controls are
  identified below. Requested lists the calls the model made. Questions lists
  the steps on which the driver saw a prompt and sent keys. A dash means none.
  On an edit rejection the preceding read gets Allow once. The last columns
  show final file content, counts across both trees, prefixes of actual model
  receipts, and checks on saved data. `no followup` means no tool receipt before
  stopping. It does not prove a negative about all possible side effects.
* [screens.txt](screens.txt) contains actual prompt text and selected redraws.
  ANSI positioning, box edges, duplicate fragments and whitespace were
  normalized. Incomplete redraws can omit rows. [tools.tsv](tools.tsv) gives
  the names actually advertised in the first tool-bearing model request.
* [files.tsv](files.tsv) compares the complete HOME and project recursively.
  Each bracketed header gives entry counts and SHA-256 of sorted JSON snapshots
  before and after. Each entry has its relative name and both SHA-256
  values. `/` is a directory, `->` a link, `-` absent, `=` unchanged. `@N` reuses
  the entire row at one-based file line N, `^N` only its path and `^N/file` appends a child name to it.
  Private paths
  and session names are redacted after hashing. Snapshots include ordinary
  program writes and the intentional test edit. They exclude the fixture
  server, injected files outside the two trees and the optional empty parent
  Git repository used in later Kilo and 1.x trials. No claim about transient
  writes, metadata, other directories or writes after termination.
* `base` omits the override. `none` has only fixture settings, `clean` has
  no profile on disk. `allow` and `deny` target echo or the closest native
  equivalent. `global` allows everything, `ask` requests questions. `project`
  pairs a user deny with a local allow. `prompt` passes the first line in
  argv. `empty` types it later on the PTY. `resume` starts a real conversation
  without the switch, obtains its exact ID or file, and relaunches with the
  switch. `off` reverses this. The seed is a model turn without tools.
  `blank` observes initialization without a profile or model turn. `setup`
  drives Goose's manual configuration wizard. No piped or headless substitute
  for the interactive launch was used.

All requested versions were obtained. At lookup the newest stable upstream
releases for Goose, Hermes and Pi matched the pins. Kilo's newest CLI on npm
was 7.11.3. OpenCode's npm channel was 1.19.6 and its GitHub release was
2.7.0. Source references below are relative to those exact release tags
unless stated otherwise. Historical identifiers give the earliest direct
evidence found for a setting. They do not imply the same semantics in every
intervening version.

## Goose

**Ran.** Auto ran all three operations. `mode` sets `GOOSE_MODE=approve`.
`extra` points `GOOSE_ADDITIONAL_CONFIG_FILES` at a separate YAML file with
`GOOSE_MODE: approve`. Both asked on a clean start, with a profile, without an
initial message and on resume. Both stopped asking when omitted. Allow returned
the marker, the original text and a successful edit. Deny returned declines
and left BEFORE. Always on shell also covered the next read. It saved shell
and edit in `~/.config/goose/permission.yaml`. Ordinary Allow left
`config.yaml` untouched but the session's `goose_mode` in
`~/.local/share/goose/sessions/sessions.db` became approve. This includes the
resumed conversation.

The native user rules are whole-tool lists. In approve mode an allow for
`shell` ran silently and never-allow blocked it even with an opposite
`.goose/permission.yaml` in the project. Auto itself skipped that deny.
Direct mode overrode explicit Auto. The additional file lost to user Auto.
A saved Approve still asked. A separate stdio MCP server advertised its canary tool in both override
runs and the matching control. The tool list was stable. Mode also enters the
system prompt. No evidence of a sandbox or trust toggle.

The setup picker preselected Auto. Accepting the default wrote
`GOOSE_MODE: auto`. The bytes cannot identify deliberate selection. With the
variable preset, setup skipped the picker and saved no mode. Even a future
conditional launch would have to omit the variable for any inherited
`GOOSE_MODE` or mode in `/etc/goose/config.yaml`, the path list in
`GOOSE_ADDITIONAL_CONFIG_FILES`, or the user config. Resolve an absolute
`GOOSE_PATH_ROOT` to `config/config.yaml`, otherwise use
`$XDG_CONFIG_HOME/goose/config.yaml` or `~/.config/goose/config.yaml` on Linux.
Read YAML before launch and treat unreadable or ambiguous inputs as unknown.
This check alone cannot prevent the session write.

```text
Tool approval request
{ "tool_name": "shell", "arguments": { "command": "echo DURE_PROBE" } }
◆ Goose would like to call the above tool, do you allow?
│ ● Allow (Allow the tool call once)
│ ○ Always Allow
│ ○ Deny
│ ○ Cancel
```

**Read** [aaif-goose/goose v1.64.0](https://github.com/aaif-goose/goose/tree/v1.64.0/crates).
No affirmative launch flag in `goose session --help` or `goose run --help`.
Under `crates/goose/src/`, see `config/paths.rs:7-49`,
`config/base.rs:157-177,200-207,529-551,799-815,1330-1336`,
`config/permission.rs:13-54,209-270`, `permission/permission_inspector.rs:159-191`
(Auto, Approve and heuristic SmartApprove), `agents/prompt_manager.rs:124-131`
and `agents/state_machine/tool_approval.rs:107-118`. Under
`crates/goose-cli/src/`, `commands/configure.rs:208-251,276-298,1523-1555,1844-1881`
covers setup and permissions. `session/builder.rs:711,847` sets session mode,
`session/mod.rs:907-923,2290-2330` covers persistent `/mode` and confirmation.
`gold` 1.0.0 started with the variable and ran silently. The mode is absent at
1.0.17 and present at 1.0.18 in `crates/goose/src/agents/agent.rs:340,419`
and `config/base.rs:292-295`. The extra-file variable appears in 1.34.0
`config/base.rs:155` after 1.33.0.

## Hermes

**Ran.** `hermes chat --tui` with and without `-q`, and `--resume ID`, ran
silently. A saved `approvals.mode: manual` also let this benign command
through. A saved `approvals.tools` entry for `terminal(command=echo *)`
allowed or blocked it as specified. A contrary `.hermes/config.yaml` in the
room did not displace the profile deny. A wildcard allow ran silently and a
wildcard ask gated the command, read and patch. That last policy asked on
resume. The choices were Allow once, Allow this session, Always allow, Deny,
or tell Hermes what to do instead. Once ran the tools, Always added
`command_allowlist` to the profile and Deny returned BLOCKED. These are
settings tests. No supported additive command-line or inline-environment
policy was found. The real installer helper `seed_config_file` created a
profile with no active approvals key. I did not complete a provider wizard.

**Read** [NousResearch/hermes-agent v1.1.2](https://github.com/NousResearch/hermes-agent/tree/v1.1.2).
`hermes_cli/_parser.py:17,150-155,202-215,312-325` and
`hermes_cli/main.py:2517-2523` cover `--yolo` / `HERMES_YOLO_MODE`,
`-z` one-shot bypass, `--ignore-user-config` and `--safe-mode`. The latter
also drops MCP and other customization. `hermes_cli/config_backend.py:3-17,34-35,102,186-194,278`
and `hermes_cli/config.py:498-511` cover `$HERMES_HOME/config.yaml`
(default `~/.hermes`), profiles (`-p`, `--profile`), backend selection,
`HERMES_IGNORE_USER_CONFIG` and the managed `/etc/hermes/config.yaml` overlay.
Moving the profile or replacing the backend replaces the source of settings.
`hermes_cli/config_defaults.py:1577-1613`, `approval/context.py:384-465,510-530`,
`approval/gate.py:63,460-471,1623-1666`, `approval/floors.py:31,260`,
`approval/tool_policy.py:1-28` and `approval/allowlist_file.py:15-46` cover
smart/manual/off for dangerous operations, smart policy, unattended,
single-query and cron decisions, command deny globs, per-tool rules
(deny beats ask beats allow) and saved grants.
`hermes_cli/commands.py:211-215`, `approval/yolo.py:1-8,109-114` and
`approval/preapproved.py:1-9` distinguish `/yolo`, persistent `/approvals`
and per-chat `/approvals preapproved`, which refuses new requests.
`approval/write_approval.py:2-6,41-48` concerns memory and skill writes.

## Kilo Code and OpenCode

**Ran.** With no override each executed the three tools silently.
For Kilo substitute `KILO` for `PREFIX`, for OpenCode use `OPENCODE`.

* `perm` sets `PREFIX_PERMISSION={"bash":"ask","edit":"ask","read":"ask"}`.
  `map` instead uses `{"bash":{"*":"ask"}}`.
* `content` sets `PREFIX_CONFIG_CONTENT` to
  `{"permission":{"bash":"ask","edit":"ask","read":"ask"}}`.
  `file` points `PREFIX_CONFIG` at a temporary JSON file with that permission
  block. `dir` uses `PREFIX_CONFIG_DIR` and the provider's standard filename.
  Config files include their schema. For 2.x the directory fixture also
  supplies a loopback fallback because this option replaces the global root.
* `native` uses `OPENCODE_CONFIG_CONTENT` with a `permissions` array containing
  `{"action":"shell","resource":"*","effect":"ask"}` plus read and edit.
  In 2.x `perm` alone had **no effect**.

Kilo and 1.x asked with all four carriers. Both map probes also turned a
saved deny into a question. In 2.x the current and migrated JSON forms worked.
In the direct override tests a user's `bash: {"echo *":"allow"}` became a
question, as did global allow. Global ask still asked. The critical control
is `base-deny` versus the corresponding `*-deny-once`. A native deny blocked
the tool before injection. Under the override the PTY let Allow once run it
and the loopback model received DURE_PROBE. The project allow beat the user
deny in the controls. Explicit config files loaded before project settings,
so that project allow still ran silently. Inline overrides loaded later and
asked instead. The additional Kilo and 1.x directories also won over the project allow.

Allow once returned the marker, original text and successful edit.
Kilo and 1.x displayed **Allow once / Allow always / Reject**, followed
by a separate Confirm for Always. Kilo displayed "permanently" and wrote
user permissions. OpenCode 1 displayed "until OpenCode is restarted" and
kept these grants in memory. 2.x displayed **Allow once / Always allow /
Reject**. One selection saved project grants in the SQLite `permission`
table for shell (`echo *`), read and edit (`*`). Reject stopped the chain.
Kilo also displayed a feedback box. Rejected edits left BEFORE and the
driver did not see a success receipt. Independent read and edit rejection
cases avoid inferring their behavior from a stopped shell turn.

Kilo's clean startup created only a schema in `kilo.jsonc` plus a migration
marker. A pre-existing global file lacking an explicit Bash preference got
`permission.bash: allow` even on a control launch. The clean-profile
`echo *` exception also ran without asking. OpenCode's blank starts showed
no saved approval mode in the observation window. No account onboarding
was performed. Kilo's captured sandbox snapshots had `enabled: false` in
both conditions. No isolation or trust guarantee follows from this check.

Kilo and 1.x asked on exact resume and with input typed later. Removing
`perm` on relaunch restored silent execution. On both 2.x releases, a fresh
service with `content` asked. With one service start recorded, adding the
variable on the next client (`attach`) ran silently. Removing it on that
client (`warm`) **still asked**. A private server asks on resume but changes
the service topology.

The Kilo and OpenCode profiles include a selected model, disabled web fetch
and a disabled MCP definition. The sentinel remained in the tested files.
In separate `mcp` cases the profile starts a local stdio server implemented
in `probe.py`. Kilo and 1.x advertised its canary to the model with and
without the switch. Both 2.x versions listed the server's tools but did
not expose the canary directly in the first model request in either run.
This leaves end-to-end MCP access unproved. For 2.x either
`model-a` or an early `big-pickle` fallback reached the local fixture, even
in controls. Model preservation is inconclusive there. In the directory
test web fetch reappeared. Compare the actual tool sets for global
permissions too. A separate or replaced root cannot promise to preserve
the profile.

**Read** [Kilo-Org/kilocode v7.11.3](https://github.com/Kilo-Org/kilocode/tree/v7.11.3/packages)
and [anomalyco/opencode v1.19.6](https://github.com/anomalyco/opencode/tree/v1.19.6/packages).
Paths below start at `packages/`.

* Kilo `core/src/flag/flag.ts:45-46,131-147`,
  `opencode/src/config/config.ts:211,442,462-491,704,777-849,912-930,985-1034`,
  `opencode/src/kilocode/config/sources.ts:59-60,90-139,158-190` and
  `opencode/src/kilocode/config/config.ts:41,480-579`. Global files are
  `~/.config/kilo/{config.json,kilo.json[c],opencode.json[c]}`. Project
  files are kilo or opencode JSON/JSONC and config directories including
  `.kilo` and `.kilocode`. See `opencode/src/kilocode/agent/index.ts:27-61,396`
  and `opencode/src/agent/agent.ts:160-179,362` for defaults and agent rules.
  `opencode/src/permission/index.ts:630-655` saves Always. Sandbox state
  uses `opencode/src/kilocode/sandbox/store.ts:19,59-75`.
* OpenCode 1 `core/src/flag/flag.ts:22,69-70`,
  `opencode/src/config/config.ts:141,240-274,374,415-441,482-489,530-577`.
  Global `~/.config/opencode/{config.json,opencode.json[c]}`, project
  `opencode.json[c]` and `.opencode`. In both families the config loader
  includes remote well-known, organization and managed sources, project
  disable variables, legacy tools and agent rules. The late permission
  merge can replace a nested map. See `opencode/src/agent/agent.ts:130-149,293`
  and `opencode/src/permission/index.ts:28-35,51,73,133-156`.
* In Kilo / 1.x respectively, `opencode/src/cli/cmd/tui.ts:186-196,547` /
  `:147-157,332` route `--auto`, `--yolo`, `--dangerously-skip-permissions`
  to auto-approval. `tui/src/app.tsx:984-1001` / `:946-955` toggles it.
  Kilo also saves `/auto-approve` and aliases via
  `opencode/src/kilocode/cli/cmd/tui/app.tsx:287-308`. Prompt implementations
  are `tui/src/routes/session/permission.tsx:176-211,523-543` /
  `:138-171,405-423`. Disabling automatic answers cannot cause an
  already-allowed tool to generate a question.

**Read** [OpenCode v2.6.7](https://github.com/anomalyco/opencode/tree/v2.6.7/packages)
and checked the [v2.7.0](https://github.com/anomalyco/opencode/tree/v2.7.0/packages)
server environment mapping. `cli/src/server-process.ts:39,123-134` reads
file, content, directory and project-disable options, with no permission
variable. `core/src/config/discovery.ts:13-33,90-143` and
`core/src/config.ts:338-360,427-449` cover global and project
`opencode.json[c]`, supplementary directories, overlays and managed sources.
See `core/src/config/normalize.ts:196-205,584-610`,
`core/src/v1/config/migrate.ts:28-34`, `core/src/config/plugin/agent.ts:64-101`
and `core/src/permission/policy.ts:71-134` for migration, agent rules,
last match and fallback grants. See `core/src/permission.ts:429-439`,
`core/src/permission/saved.ts:66-80`, `core/src/permission/sql.ts:7-19` for
persistence. `cli/src/commands/commands.ts:15-20,49-58,73-93`,
`cli/src/commands/handlers/default.ts:47-57,137`,
`tui/src/context/permission.tsx:14`, `tui/src/config/index.tsx:197,343`
and `tui/src/component/dialog-config.tsx:161-166` cover `--auto` and
`session.permissions` (prompt or autoaccept for pending requests).
`tui/src/routes/session/permission.tsx:202-257` and
`tui/src/util/permission.ts:165-173` define the choices.

**Older binaries.** Kilo 1.0.0 (`kold`) and 1.0.16 (`k16`) ignored
`KILO_PERMISSION`. The 1.0.17 source has it in
`packages/opencode/src/flag/flag.ts:10-16`. The next published Linux build
found, 1.0.19 (`k19`), asked. OpenCode 0.4.29 (`oa`) ignored the variable,
0.4.30 (`ob`) logged the parsed rule but still ran echo. OpenCode 0.5.0
(`oold`) ignored content. None refused startup or treated the variable as
a message. Historical `packages/opencode/src/config/config.ts:113-114`
in 0.4.34 shows permission loading. Content appears at 0.6.4 lines 37-39
after 0.6.3. The file option existed by 0.4.0 and directory by 1.0.0
(`packages/opencode/src/flag/flag.ts:3-8`). The 2.x server read file and
content by 2.0.0 (`packages/cli/src/server-process.ts:106-111`). The first
version actually prompting for this command in OpenCode remains unknown.

## Pi

**Ran.** Default, delayed prompt, resumed and the shipped example via
`-e examples/extensions/permission-gate.ts` all ran echo, read and edit
without asking. `--exclude-tools bash` removed the tool. `--approve` loaded
a project setting that added grep. `--no-approve` skipped it. Both ran the
three tools silently. A blank start wrote `lastChangelogVersion` in
settings, with no approval mode. There is no built-in command-rule format
to seed with an echo allow or deny, global ask or conflicting project policy.
An arbitrary extension could implement its own policy. That would require
new code, and loading or suppressing extensions affects other behavior.

**Read** the published `@earendil-works/pi-coding-agent@1.12.0` package.
`pi --help:23,31,36-46,59-60,66`, `dist/cli/args.js:145-174,266-270,377-378`
cover output `--mode`, `--agent-dir`, tool inclusion/exclusion, built-in
and extension switches, MCP and project trust. `docs/configuration.md:3-30`,
`docs/settings.md:3,39-63` and `docs/security.md:3-7,27-33,59-82` cover
`~/.pi/agent/settings.json` or `PI_CODING_AGENT_DIR` and trusted
`.pi/settings.json`. `docs/extensions.md:7-9,125-133,2803-2813,2924,3343`
and `examples/extensions/permission-gate.ts:11-28` describe user and project
extensions, tool interception, extension-defined commands and UI.
`/reload` can reload that code. No native session command or older positive
switch was found for Pi or Hermes.

## Reproduction and limits

Use an isolated Linux lab **outside** this checkout. The scripts need Python
3.11+ with SQLite, Git, Node and the actual programs. They do not edit Dure.
The lab layout below uses the archives I fetched. Extract tarballs to the
named destinations with their top-level directory removed, except for the
GitHub binary releases (keep the executable) and the 0.5.0 npm package (keep
`package/`). Use Node's Linux x64 build. The older Goose additionally needs
`OLD_SSL` pointing to a directory containing the OpenSSL 1.1 libraries.

* `goose`, `old/goose` from aaif-goose/goose releases v1.64.0 and v1.0.0,
  `goose-x86_64-unknown-linux-gnu.tar.gz` and `.tar.bz2` respectively.
* `2.6.7/opencode`, `2.7.0/opencode` from anomalyco/opencode GitHub
  releases `opencode-linux-x64.tar.gz`. npm did not have 2.6.7.
* npm `opencode-linux-x64` versions 1.19.6, 0.4.29, 0.4.30 and 0.5.0 in
  `oc1`, `old/oc0.4.29`, `old/oc0.4.30` and `old/package`. The old Bun
  resolver could not install the provider on startup. I supplied its
  provider cache from the separate SDK install below. No CLI binary edits.
* npm `@kilocode/cli-linux-x64` versions 7.11.3, 1.0.0, 1.0.16 and 1.0.19
  in `kilo`, `old/k`, `old/k16` and `old/k19`.
* NousResearch/hermes-agent tag v1.1.2 source in `hsrc`. The separate
  Node 26 toolchain is for its TUI. The probe's Node server uses Node 24.

```sh
npm install --prefix nodes --ignore-scripts --no-audit --no-fund node-linux-x64@24.24.0
npm install --prefix pi --ignore-scripts --no-audit --no-fund @earendil-works/pi-coding-agent@1.12.0
npm install --prefix sdk --ignore-scripts --no-audit --no-fund @ai-sdk/openai-compatible@1.0.8
npm install --prefix hs --ignore-scripts --no-audit --no-fund node-linux-x64@26.15.1 pnpm@12.15.0
uv venv --system-certs --python 3.14 envh
uv pip install --system-certs --python envh/bin/python -e ./hsrc
(
  export PATH="$PWD/hs/node_modules/node-linux-x64/bin:$PWD/hs/node_modules/.bin:$PATH"
  cd hsrc
  pnpm --filter 'hermes-tui...' install --frozen-lockfile
  pnpm --dir ui-tui run build
)
```

Set `S` to the absolute directory containing this note. For example, the two
sides of the explicit-deny check are reproducible with

```sh
export LIMIT=165
python3 "$S/probe.py" o base deny once prompt shell > o-base-deny-once-prompt.log
python3 "$S/probe.py" o perm deny once prompt shell > o-perm-deny-once-prompt.log
```

The first five arguments are the five ID fields. The last is the comma-separated
tool plan, usually `shell,read,edit` or just `shell` for precedence probes.
For a read-only rejection use `read` and for edit rejection use `read,edit`.
Use `python3 "$S/report.py"` from the lab to regenerate the text summaries
next to the script from the five-field log filenames. This replaces the
summaries, so run on a copy for a partial replay. Raw PTYs and SQLite files
remain local. Hashes vary with ports, timestamps and generated IDs.

The following replays the observed call sequence for each retained case.
When Reject stopped a longer plan it is enough to replay through that call.

```bash
while IFS= waits for tool replies, then terminates
its PTY group. Detached workers are matched only by the unique disposable
HOME. This is a bounded observation, not a complete graceful-shutdown trace.
I retried startup timeouts, missed redraws and incompatible fixture requests.
The retained rows define coverage. I tested precedence most extensively on
the primary switches. I did not cross every alternate file, directory, tool,
answer, version and resume combination. No external MCP service, enterprise policy,
custom plugin suite, remote runtime, Dure native app, other OS, mobile device
or release was tested. This is measurement only.
\t' read -r id profile steps rest
do
  if [[ $id == case ]]; then continue; fi
  IFS=- read -r program switch rule answer start <<< "$id"
  if [[ $steps == - ]]; then steps=shell; fi
  python3 "$S/probe.py" "$program" "$switch" "$rule" "$answer" "$start" "$steps" > "$id.log"
done < "$S/runs.tsv"
```

The driver answers recognized prompts, waits for tool replies, then terminates
its PTY group. Detached workers are matched only by the unique disposable
HOME. This is a bounded observation, not a complete graceful-shutdown trace.
I retried startup timeouts, missed redraws and incompatible fixture requests.
The retained rows define coverage. I tested precedence most extensively on
the primary switches. I did not cross every alternate file, directory, tool,
answer, version and resume combination. No external MCP service, enterprise policy,
custom plugin suite, remote runtime, Dure native app, other OS, mobile device
or release was tested. This is measurement only.
