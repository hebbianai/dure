---
name: dure-cli
description: Choose the right identifier for a `dure` command — an Agent's name or ID, a Session with its workspace, a server's host ID or backend profile, a Space, pane or project. Use alongside the `dure` skill when a command refuses what you named, or when you inspect, read, send to or wait on a session by its ID.
---

# Dure CLI: what a command wants to be given

`dure skills get dure` is the guide: what you can do, and the page for each
subject. `dure <command> --help` has every option and what a command prints.
This page is about what both take for granted: the kind of name or ID a
command wants. A command that was given the wrong kind refuses and says which
it takes.

- **Agent name** (`worker`, or `project/worker` when names repeat): what
  `read`, `send`, `send-keys`, `wait`, `inspect`, `logs`, `enter`, `stop`,
  `remove` and `runs` take. A name that agents in several projects share
  selects the one in your own project (not for `stop`, `remove` and `runs`).
  One that still fits several is refused with each of them, and nothing is
  done.
- **Agent ID** (`agent-…`): goes wherever a name goes, and is exact. It is
  what a message in your inbox names as its sender, so answer with
  `dure send AGENT_ID`. `dure runs show NAME` gives it.
- **Session ID with its workspace ID**, as `dure ls` prints them: the pair
  that needs no app. `read`, `send`, `send-keys`, `wait` and `inspect` take
  the Session with `--workspace ID` in place of a name; `inspect` also takes
  it alone. `attach` needs both.
- **Host ID** (`host-…`) and **backend profile**: two names for one server.
  `dure client host add` prints the host ID, which `--host` takes.
  `--backend` takes the profile that `dure profiles add` or
  `dure backend install` made, and `dure profiles list` shows them.
- **Space, pane and project IDs**: `dure spaces list`, `dure spaces show SPACE`
  and `dure projects list` print them, for `dure run --space`,
  `dure run --project` and `dure client`. The ID of a pane that shows an
  agent also selects that agent for `read`, `send`, `send-keys`, `wait`,
  `logs` and `enter`.

Text shows an ID by its first 8 characters. Any 6 or more from its start
select an Agent, its Session or a Run, with or without `agent-`. One that
fits several is refused with each of them. `--json` keeps whole IDs.

```sh
dure ls                        # one row for each Session, with its workspace
dure spaces show desk-Jd7tlL   # the panes of a Space and the Session in each
dure projects list
```

`dure ls --help` explains each column, what a page leaves out and how to list
every Session or every backend. A Session that `dure ls` doesn't list is not
thereby down: the table's last line says whether live ones were left out.

## Where the rest is

- Start an agent, a start that waits for the person:
  `dure skills get dure run`. `dure run --help` says where its files land.
- Wait for the agents you started: `dure skills get dure children`.
- Read an agent, send to it, follow a message, send keys:
  `dure skills get dure send`.
- Find an agent that ran before, resume or move it:
  `dure skills get dure recover`. Stop or remove one:
  `dure skills get dure stop`.
- Accounts and limits: `dure skills get dure accounts`. Panes and Spaces:
  `dure skills get dure panes`. Another computer:
  `dure skills get dure servers`.
- A lookup that fails: `dure skills get dure diagnostics`.

## If `dure` doesn't recognize something here

This page installs apart from the program, so it can be older or newer than
the `dure` you run. When a command or option named here is refused as
unknown, that is the likely cause: don't guess another spelling. Read
`dure <command> --help`, see with `dure skills status` whether this skill is
`outdated`, and bring the shipped skills in step with
`dure skills install --global`.
