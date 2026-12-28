---
name: dure
description: Coordinate with other Dure agents through the `dure` CLI — see who is running, start another agent on a project or Space, schedule durable runs, read or send to a teammate's terminal, place and close client panes, claim the issue, branch and paths you work on and check for overlaps, take turns on heavy builds and tests, see which worktrees hold the host's disk space and reclaim finished ones, add a server over SSH and set up a backend there, reach the orchestration contract for dispatched work, and ask the person a question or show them a file in Work. Use when working as part of a multi-agent Dure session, when you run heavy builds or test suites, when you ask, show or tell the person something, when asked to check for instructions, declare or check who works on what, hand work to another agent, run something on a schedule, open work in a pane, or work on another server.
---

# Dure CLI

For website inspection and interaction in Dure, load the Browser guide with
`dure skills get dure-browser`. It owns existing-tab discovery and shared
control. For coordination, sessions and pane commands, read the guide below.
When you write to the person, choose the form that fits:

| You have | Use |
|---|---|
| a choice for them | a `dure` block at the end of your response, or `dure notify --option A --option B -- "question"`; not a numbered list |
| a value you need from them | `dure notify --field NAME -- "question"` |
| a picture, page or document | a line `file: PATH` in the `dure` block, or `dure notify --file PATH -- "what it shows"` |
| over a minute of work on their message | `dure notify --progress -- "one line"`, before you start |
| several things to compare | a Markdown table |

Add `--permission` only to a question that asks leave to spend money, delete,
publish, give access or sign in. What `dure notify` keeps is in your
conversation with the person in Work, on the computer and the phone. It is also
your answer when they wrote to you there: your final response is then not sent,
so put the whole answer in it. Only `--progress` is no answer; it shows while a
message of theirs waits for one. When the person has to act or would want to
know now (a blocker, the end of long work), tell them with `dure notify "..."`.
The guide says when to stay quiet.

When a message of theirs says that your final response returns by itself, it
can end with files, a question or both. The block is the last thing in the
response. The person sees the files, and the choices as buttons:

````text
```dure
file: sales-by-month.png
question: Which version goes in the report?
- The chart
- Only a table
```
````

Give a command the person should run in a fenced code block of its own: the
exact text to paste, without `$`. Say why first. The block gets a copy
button. Short references stay inline.
To open a file large in front of the person at this computer, use
`dure client pane open file PATH --window` (MCP: `app_file_present`); without
`--window` it opens in a pane beside yours. Both render in Dure without a
sign-in, unlike a hosted link tied to one account.
The guide also covers `dispatch.deadline.set` / `dispatch.deadline.get`
for durable coordinator attention.
When a new agent takes over another's work, end the old one with
`dure stop OLD --keep`: it stays for reading and starts again only when someone asks.
A session does one job, as far as possible: give a new job that has nothing to
do with yours to another agent, and say when yours is done. When you compact
often, or messages come faster than you finish them, the guide's "One session,
one job" says how to hand part of your work to another agent.
Other agents and the person's programs run as the same user as you, so a signal
can reach them. Stop only processes you started, by the process or process group
ID you recorded when you started them: never by name or pattern (`pkill`,
`killall`), and never from a list parsed out of command output. Check that each
ID is a number above 1 before you signal it; 0 is your own process group.
Wrap heavy builds and test runs (`cargo test`, `cargo build`, `pnpm test`,
`xcodebuild`, full test suites) with `dure turn -- <command>` so agents on the
same computer take turns instead of slowing each other and the person down;
`dure turn --list` shows who runs and who waits. Quick checks (single-file
lints, `git` commands) need no turn.
To work on another server, add it yourself with `dure client host add`: it puts
the server in the running Dure app's SSH host list and prints the host ID that
`--host` takes (`dure backend install`, `dure profiles add`,
`dure client project add`). Pass `--fingerprint SHA256:...` there only with a
fingerprint the person or the server's provider gave you, never one Dure
printed. The guide's "Add a server" covers it.

Use the `dure` executable selected for this session for both the guide and later
commands. If the session supplies an explicit CLI path, keep using that path;
do not switch to another installation after a failure.

Read the guide bundled with that executable before issuing commands:

```sh
dure skills get dure
```

The guide follows the installed CLI version and works without a running app.
Use that same CLI's `--help` for details not covered by the guide. If `skills get`
is unsupported, report the version mismatch and use `dure --help` and the relevant
command's `--help` for read-only discovery. Updating Dure restores the guide;
reinstalling this skill alone does not update the CLI. Do not guess mutations or
switch tools silently after another error.
