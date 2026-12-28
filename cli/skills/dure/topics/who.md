# Dure: who

## Check who's around

`dure whoami --json` returns the current registry identity and its `source`.
In a Chat agent's tool shell it is the Agent the backend names there
(`DURE_AGENT_ID`, source `caller_agent`). Otherwise an explicit managed
Session must have exactly one registry owner. An agent the registry does not
have, such as a headless `dure run --runtime chat`, is named by the Run that
started it on this computer's backend, and fields no record gives are null.
Missing or ambiguous owners fail instead of selecting another agent from the
same folder. Outside a managed Session and a Chat tool shell, `--agent NAME` can
select a target explicitly. The working-directory fallback requires one agent in
the nearest matching worktree.
`dure logs --help` explains scrollback reads and works without a running app.

```sh
dure ls                      # canonical Sessions + exact liveness
dure ls --backend devbox --json
```

`ls` queries the selected backend's `sessions.list` authority. A connected
client may add presentation labels for an exact generation, but `agents.json`
is never the Session inventory or liveness source.

`ls` lists the Sessions of every project on that backend. `CPU` and `PROCS`
(`processLoad` in `--json`) show what each Session's process tree used over
the Host's last few seconds: percent of one CPU (two busy cores read `200%`)
and its live processes, sub-agents and test runs included. When the machine is
slow, `dure ls --all-backends --alive` shows which Sessions, in which
workspaces, carry the load.

`dure inspect` accepts a Session ID. Given a `pane-...` ID, use
`dure client pane state <pane-id> --json` for the mounted pane, or
`dure client observe --json` to find its session/workspace binding. Inspect that
Session with its workspace and owning backend. `inspect --json` exposes
`conversationId` and `runtime.conversationIdentity` when observed by the Host;
it does not infer the provider's conversation log path.
