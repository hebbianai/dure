# Dure: accounts

## Choose a Run account

Without `--account` a Run, headless or not, uses the provider account selected in
the app. While the app is closed it uses the account the app last selected, or the
provider's default login when the app selected none or never ran on this computer.
A last-selected account that is signed out or no longer on the backend is refused
by name before anything starts; the Run never moves to another login.
A child Run does not take its parent's account. On a server without the app, an
agent on a registered account that starts a Run of the same provider passes its own
account (the ACCOUNT column of `dure ls`) with `--account`; otherwise the child
uses the provider's default login there.
Use `dure run --account ACCOUNT_ID ...` to pin an exact app account or one
registered on the backend (`dure recovery get PROVIDER` lists them), also while the
app is closed, or `--account default` for the provider's default login. An explicit
unavailable account fails before launch.
The Run receipt's `plan.request.executionProfile` records the non-secret account
reference and credential generation. Human output includes `account`; `dure ls`
shows the account an agent runs on (`provider_default` for the provider's default
login), or `unknown`.
Automatic account recovery treats a recovery group as a closed boundary first:
an account named in any group shares agents only with accounts it stands in a
group with (`dure recovery --help`). Accounts in no group move only within
their own organization or between personal plans. Add
`--no-recovery` to keep the Run on its account even then; at its limit it waits
instead. An agent on a registered account that is not on the recovery list also
stays there. `dure runs recovery NAME on|off` changes either later. While
recovery switches accounts, `dure recovery get` marks each account the list
leaves out `not on the recovery list`, and `dure runs switch-account` says so
when it moves an agent to one.

## Switch an existing Agent's account

Claude and Codex use the same backend transition as the UI account selector.
It preserves the conversation and current Chat/Terminal mode. It works without
an open app, with local or SSH backends; keep the same `--backend ID` throughout.

Antigravity Agents switch the same way. Antigravity finds a conversation by its
account's folder, so the first switch that keeps one makes an account share its
conversations: from then on they are listed with those of the person's other
Antigravity accounts. The preview's `sharesConversations` names each account and
where its old folder stays. Applying it also needs `--share-conversations`;
`--confirm-restart` alone is refused. The flag is for the person to give, so it
is refused inside an agent's session: show them the preview, and they switch the
agent in the app or run the Apply command in their own terminal. It is also
refused while another Antigravity process runs on the account.

```sh
dure accounts list                # each login once, per provider: IDs, profile name, sign-in, usage, pace, agents
dure accounts usage [PROVIDER] [--account ID] [--hours N] [--backend ID] [--json]   # Claude and Codex calls and tokens per agent on this host, last 24h (1–720h)
dure recovery get codex --json    # adds policy, generations and registeredAccounts
dure runs switch-account worker --account ACCOUNT --json  # preview only; ACCOUNT is a name or ID
dure runs switch-account worker --account ACCOUNT --confirm-restart --json
dure runs switch-account worker --account ACCOUNT --confirm-restart --when-idle --json  # switches once idle
```

Agents launched, resumed or imported by the app have no Run record; select them
by name, `project/name`, Session ID or Agent ID from `dure ls`. A Session ID also resolves
through the backend after the app lost its Agent list: `dure ls --alive`, then
`dure runs open <session-id> --space ID` reattaches that live Session to a pane
without restarting it. A closed, stopped Agent
restarts with the selected account and its retained conversation. Naming the
account ID and sign-in a running Agent already uses changes nothing (`unchanged`);
if its provider stopped, `dure runs resume NAME --confirm-restart` relaunches it. An ambiguous
name is refused with a command for each candidate; use `project/name`.
Accounts must be
registered for that provider on the owning backend; display names are not IDs.
In the desktop app, first add an unregistered account under **Settings → Agents**.
On a headless backend, `dure accounts add codex --name work --backend ID` signs
one in on that host and registers it as `codex-work`. It prints a page for the
person to open and waits; stopping it cancels the sign-in. A backend too old for
it prints the commands that do it by hand. `dure accounts list
--backend ID` then shows whether each login is signed in on that host, how
much of its limits it has used, and whether no agent has run on it through
Dure yet: a Terminal session switched there may open on a one-time provider
notice, so read it with `dure read` before you send. `dure accounts help` has
the exact sign-in commands. Dure never copies credentials between machines.
`--account default` explicitly selects the provider's default credentials and
needs no registration.

Preview returns `continuation.start`, `retry` and `status`: retain these exact
commands. The apply/retry command pins the Agent, current mode, source revision,
account generation and request key. After response loss, inspect status before
retrying that command; do not repeat the name-based command with a new key.
The backend protects busy turns and unsubmitted input. A switch does not resend
failed work or enable automatic switching. When the Agent stopped on a failure, for
example at a usage limit, the preview and the result say so and print the `dure send`
that continues its work (`accountSwitch.lastTurnFailure`: `reason` and `continueWith`).
An Agent whose account's limit or sign-in stopped its turn is told to continue by its
new session's first prompt, or in Chat by Dure's next message, and the result says so
(`continued: true`); send the command only if it does not go on. Any other Agent stays
idle until you send it.
Codex in a terminal reports
only a stop at its sign-in, so after any other failure read it with `dure read`. A busy refusal is `refused`: nothing
changed, and `error.reasonCode` says why (`agent_working`, `agent_background_work`,
`agent_attention_required`, `controller_input_pending`). For Claude,
`error.backgroundWork` lists the background shells, monitors, subagents and
workflows its records show still running (kind, id and description; at most
16, with complete counts), and `error.backgroundWork.scheduled` the session
cron jobs still pending (id, schedule and `recurring`). Wait for that work,
then run the same retry command; never force-stop a source to change accounts.
Cron jobs and wakeups alone do not hold a Terminal session's switch, so do not
delete them first. Claude Code usually brings cron jobs back when it resumes,
but drops a pending ScheduleWakeup. The resumed conversation is told when its
restart was asked for and when its new session started (UTC), since a job due
in between may not have fired, and the jobs' ids and schedules, to check
CronList and create only what is missing, and is given the ScheduleWakeup
call that sets its wakeup again, with the time left.
Where a refusal lists only cron jobs (a Chat session, or an older session Host),
delete them inside the session (CronDelete with the id) and create them again after.
In a Terminal session, exiting Claude Code stops background tasks, and "Move to
background and exit" keeps the conversation running without a pane on the old
account.
The preview's `source` is `running` or `stopped`. Applying to a `running` Agent
restarts its provider process, so it loses background work it started (shells,
subagents, workflows), though a script may run on by itself. Not every session reports that work
before a switch, so let it finish before you apply. With `--confirm-restart`,
`--when-idle` waits for you: the Agent's backend keeps the switch and makes it as
soon as the session is idle, up to `--timeout SECONDS` (default a day), and the
command waits for that. If a terminal session exits meanwhile, the Agent starts
again on the new account, unless it was stopped or removed in Dure. The app shows
the switch as waiting. Stderr names what it waits on, and again when that differs
ten minutes later. Ctrl-C, a closed terminal or the timeout takes the switch back,
so nothing switches later; only a command killed outright leaves it waiting until
its timeout. Background work that still holds it after ten minutes comes with the
command that goes on without it (`--without-background-work` and its IDs). The session
loses that work, so run it only when the person, or the agent whose work it is, agrees.
The notice names the processes the session started, and the command lists them
(`--stop-processes` with their IDs and start times): Dure stops those once the old
session has ended, and nothing else. Any other script may run on by itself.
It waits only for work the session reports; run inside the Agent's own session,
`--when-idle` schedules the switch for when the current turn ends and returns at
once (`state: "scheduled"`), printing how to take it back. A preview says what already waits for the Agent; naming the account
it runs on takes a waiting switch back.

The lower-level equivalent is `dure runtime get AGENT_ID --json`, then:

```sh
dure runtime switch AGENT_ID terminal --account ACCOUNT_ID \
  --credential-generation GENERATION --expected-revision REVISION \
  --idempotency-key KEY --json
```

Use `chat` for a structured Chat source. Copy account/generation from `recovery
get` on the same backend. For default credentials, pass `--account default` and
omit `--credential-generation`.

Automatic recovery is a separate opt-in backend policy. `dure recovery --help`
describes `get`, revision-fenced `put`, and read-only `status AGENT` (a name or
ID, selected as `dure runs` selects it). The policy uses only explicitly allowed
accounts; configuring it may require Dure Pro.
Never enable it or select additional accounts without the user's authorization.
When recovery will continue an agent by itself after its usage limit resets,
`dure ls` shows when in `CONTINUES` (`in 2h 10m`). Input sent before then takes
over and ends the wait.
An agent whose last turn stopped at its provider's limit shows `error:usage_limit`
or `error:rate_limit` in `dure ls` `ACTIVITY` (`agentRuntimeState.turnFailure` in
`--json`, `chatRuntime.turnFailure` for a chat agent; Claude reports its 5-hour,
weekly and per-model limits as `rate_limit`). For a chat agent, or a
Claude or Antigravity terminal, that recovery does not continue, `CONTINUES` also says when that limit resets (`no, limit resets in
2d 3h`, `limitStop.resetsAtMs`), when its provider or this machine's usage
readings say. Do not send it work before the limit resets, unless it moved to
another account or model since: that message starts a turn that stops the same way.
Where the limit is one group of models', as with Antigravity, `CONTINUES` names
the group (`no, Gemini Models limit resets in 2h 10m`, `limitStop.models`). The
login's other models still run: `dure runtime switch AGENT_ID chat|terminal --model
MODEL` keeps the conversation and goes on with one of them, then `dure send` it a
message. On
current Hosts a `--track` message waits
instead while this machine's usage readings show the limit has not reset; its
wake is held until then and delivered within minutes after the reset, which
wakes the agent. Without such a message the reset alone does not wake it, so it
stays at the limit until recovery or someone sends it input after the reset.
