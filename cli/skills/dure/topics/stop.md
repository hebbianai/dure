# Dure: stop

## Stop or remove an agent

```sh
dure stop project/lead --keep --json        # end its session, keep the Agent
dure remove project/worker --yes --json     # stop it and remove it for good
```

`dure stop --keep` ends the Agent's session and keeps the Agent: its name,
manager, children, unread Messages and goal. It is listed under Ended until
someone removes it, and `dure runs resume AGENT --confirm-restart` starts it
again on the same conversation. Nothing else starts it: not account recovery, a
message, a deadline or a schedule. Its children go on, and their results wait in
its inbox. Its worktree stays registered to it, so reclaiming the worktree needs
`dure remove` first; `dure storage` says which Agent holds it.

When a new agent takes over another's work, end the old one with
`dure stop OLD --keep`. Until then it can start again beside the new one, for
example when account recovery moves it to another account.

`dure remove` also takes an Agent whose start failed: its Run ends as `failed`, and
its worktree and branch are kept.

`dure remove` stops the selected Agent through its owning runtime, then removes
its registration and panes. Use it for a finished temporary worker you started.
Workspaces, worktrees and conversation history are preserved, but the Agent
cannot be restarted in place afterwards: `dure runs resume <agent-id>` names its
conversation for `dure runs resume --conversation`, which continues it in a new
Agent. Use the exact Agent ID for retries or `project/name` when names repeat.

Always say which of the two you mean: a plain `dure stop` still removes. From
January 2027, it keeps the Agent. Until then it refuses an Agent that manages
others, has an open goal or has unread Messages, and says which. Both act on one
exact Agent, and refuse a name that several Agents share. To change an Agent's
account, use `dure runs switch-account` and don't stop it.
The selected Dure app, chosen by `DURE_APP_CHANNEL`, routes each Agent it presents
to its own backend. A Run the app has not opened, such as a schedule occurrence or
a headless Run on a remote backend, or any Run on a host without the Dure app, is
removed through its Run record on the backend selected by `--backend ID`,
`DURE_BACKEND_PROFILE` or the local backend; select it by Agent ID, operation ID
or Run name from `dure runs list` or `dure schedule runs`. A saved stop that
names an earlier runtime generation is planned again before it is applied.
`dure hmux stop` is another name for `dure stop`. Do not inject `/exit` or kill a PID to bypass `dispatch.stop`.
Read `dure remove --help` and `dure stop --help` for options. Exit 0 with `ok: true` confirms cleanup;
after an uncertain response, retry the same Agent ID to reconcile the saved stop.
Stopping an Agent does not submit a completion report for its assigned work.
