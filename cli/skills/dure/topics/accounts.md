# Dure: accounts

`dure accounts --help` has signing in and registering a login, `dure runs
--help` what a switch does, waits for and prints, `dure recovery --help`
automatic recovery, `dure ls --help` how a limit shows, and `dure runtime
--help` a change of model or between Chat and a terminal.

## Which account a start uses

Without `--account`, a start uses the account selected in the app, or the one
the app selected last while it is closed; the provider's default login where
the app never selected one. When that account is at its limit and recovery is
on, the start can take another account recovery allows that has room, and
says which it uses.
`dure run --account ID` names one, `--account default` the provider's default
login, and either keeps the start there, as `--no-recovery` does.

A child doesn't take its parent's account. On a server without the app, look
at your own row in `dure ls`: if `ACCOUNT` shows an account ID, pass it with
`--account` when you start an agent of your own provider. `provider_default`
there is that host's default login, which the child gets anyway.

## See the accounts

```sh
dure accounts list                 # each login: its IDs, sign-in, limits used, agents on it
dure accounts list --running       # only agents with a confirmed live session
dure accounts usage --hours 24     # calls and tokens per agent, for Claude and Codex
dure accounts usage --hours 24 --compare  # include the preceding 24 hours
```

Usage reads provider records on the selected backend. When available,
the list combines logins by agent ID. On each model, MODEL gives the agent's
share of the host's recorded tokens on that model. FORKS gives its forks'
share of that agent's tokens on the model. These unweighted counts include
cache reads and reported writes. They cannot predict plan consumption.
Use `--account` for a single login. In JSON, `agents` holds the combined
view and `rows` keeps the detail per login.

Under an agent's total,
`itself` counts its conversation, `its forks` counts its subagents and forks,
and `unknown` counts calls whose origin the records don't identify. A worker
registered in Dure has its own row. Copied history counts once. Agents with
only their own calls show just the total.

`--compare` uses two adjacent windows of the same length. Check each window
for incomplete results. In `--json`, each row's `breakdown` has exact counts
for `itself`, `forks` and `unknown`. The `previous` window has its own rows and
`complete` flag. Older backends return only the current totals.

Running agents come first, with the latest turn's age and model when known.
Use `--json` for the full list. If a Host or session cannot be read, the agent's
state is unknown. The selected backend cannot confirm sessions on another
Host or in a provider's cloud. With `--running`, the text counts each unknown
agent it omitted once, even across logins.

An account is named by its ID or name from that list, on the backend that
runs the agent. For a new login on a server,
`dure accounts add PROVIDER --name NAME --backend ID` prints a page for the
person to open, and waits for them.

## Move an agent to another account

```sh
dure runs switch-account worker --account ACCOUNT    # preview: what would change
dure runs switch-account worker --account ACCOUNT --confirm-restart --when-idle
```

The agent keeps its conversation. A running agent's provider process restarts,
and what it runs in the background (shells, subagents, workflows) is lost: let
that finish first. `--when-idle` waits for the turn to end, and for background
work only where the session reports it, which Claude's does. Without
`--when-idle` a busy agent is refused with the reason, and nothing changes:
retry with the command the refusal prints. Don't stop an agent to change its
account.

After an unclear result, run only what the switch printed after `Retry:`. If
it printed nothing, preview again: a preview changes nothing, and says whether
the agent already runs on that account (`unchanged`) and what waits. The
preview and the result also say
whether the agent goes on by itself, and whether its new session may open on
a one-time notice.

## An agent at its limit

`dure ls` shows it: `error:usage_limit` or `error:rate_limit` under
`ACTIVITY`, and under `CONTINUES` when recovery continues it by itself, or
`no` and when the limit resets (`-` where nothing says when). A message sent
before the reset starts a turn that stops the same way, unless the agent moved
to another account or model since. Where `CONTINUES` says `no`, the reset
alone wakes nobody: send to it afterwards. On a current Host, a `--track`
message sent earlier waits for the reset where that machine's usage readings
record it. The wake follows within minutes of a reset, someone typing in
the terminal or the conversation continuing. Elsewhere it starts a turn at once.

When the limit is for one group of models, the login's other models still
run: `dure runtime switch AGENT_ID chat|terminal --model MODEL` with the mode
the agent runs in, then send.

## What is the person's

The recovery policy and the accounts it may use (`dure recovery put`), and
sharing Antigravity conversations between accounts
(`--share-conversations`), are for the person to switch on. Going on without
an agent's background work (`--without-background-work`) needs the word of
the person, or of the agent whose work it is.

## Selection and recovery

A start accepts app and registered account IDs even with the app closed.
`dure recovery get PROVIDER` lists registered IDs. The receipt's
`executionProfile` names the reference and generation. Change recovery later
with `dure runs recovery NAME on|off`.

When choosing among accounts with room, Dure prefers one the lead isn't
using, then usage that would expire first. It spreads simultaneous starts.
A named or saved cloud environment keeps its login. Other cloud starts
move only to verified destinations. A default login stays when its plan or
organization is unknown.
