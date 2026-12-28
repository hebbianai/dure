# Dure: accounts

`dure accounts --help` has signing in and registering a login, `dure runs
--help` what a switch does, waits for and prints, `dure recovery --help`
automatic recovery, and `dure ls --help` how a limit shows.

## Which account a start uses

Without `--account`, a start uses the account selected in the app, or the one
the app selected last while it is closed; the provider's default login where
the app never selected one. `dure run --account ID` names one, and
`--account default` the provider's default login.

A child doesn't take its parent's account. On a server without the app, pass
your own (the `ACCOUNT` column of `dure ls`) with `--account` when you start
an agent of your own provider; otherwise it runs on that host's default login.

## See the accounts

```sh
dure accounts list                 # each login: its IDs, sign-in, limits used, agents on it
dure accounts usage --hours 24     # calls and tokens per agent, for Claude and Codex
```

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
that finish, or add `--when-idle`, which waits for it. A busy agent is refused
with the reason, and nothing changes: retry with the command the refusal
prints. Don't stop an agent to change its account. After an unclear result,
repeat only the retry command the switch printed, never the switch by name.

The preview and the result say what else matters then: whether the agent goes
on by itself, a one-time notice its new session may open on, a switch that
already waits.

## An agent at its limit

`dure ls` shows it: `error:usage_limit` or `error:rate_limit` under
`ACTIVITY`, and under `CONTINUES` when recovery continues it by itself, or
`no` and when the limit resets. A message sent before the reset starts a turn
that stops the same way, unless the agent moved to another account or model
since. The reset alone wakes nobody: send to it afterwards. On a current Host
a `--track` message sent earlier waits for the reset and wakes it then.

When the limit is for one group of models, the login's other models still
run: `dure runtime switch AGENT_ID chat|terminal --model MODEL`, then send.

## What is the person's

Automatic recovery, the accounts it may use, and sharing Antigravity
conversations between accounts (`--share-conversations`) are for the person
to switch on. Going on without an agent's background work
(`--without-background-work`) needs the word of the person, or of the agent
whose work it is.
