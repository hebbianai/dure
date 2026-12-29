# Dure: children

An agent you start with `dure run` is your child: its Run records you as its
parent. `dure run --help` has how a parent is recorded and chosen (`--parent`,
`--no-parent`), `dure wait --help` what a wait observes and returns, and
`dure runs --help` the commands that change a child afterwards.

## Start some, then wait

```sh
dure run --worktree fix-12 "fix #12"
dure run --worktree fix-13 "fix #13"
dure wait --children all --timeout 900 --json   # every child settled
dure wait --children any --json                 # one that is settled, at once if one is
dure wait --children next --after CURSOR --json # the next to settle anew
```

A child is settled when it finished a turn and is idle, needs input or
approval, exited, or its launch failed or stopped short. A living child that
never got its first prompt counts as `launch_failed` too, with `firstPrompt`
on it: send it the prompt again; don't start another. Exit 0: the condition
is met. 1: met, and a child the wait returns for needs action. 2: unknown (no
children, or the rest can't be observed). 124: the deadline came first, and
nothing was stopped. `observation.children` lists each child with its `state`
(`turn_completed`, `attention_required`, `exited`, `launch_failed`,
`launch_incomplete`, `working`, `launching`, `unobservable`), and `attention`
says what an `attention_required` child waits on. A result that observed
children carries `observation.cursor`: pass it to `next --after`, so that a
child that settled between two waits counts. `dure wait AGENT_ID` follows one
child.

Do other work first, unless that would slow the work in progress. Set a time
to expect news; when it passes, look once for the cause and clear it, or name
the decision that is needed and who can make it.

## What reaches you by itself

Each time a child finishes a turn and is idle, needs input or approval, stops
on an error, exits or is stopped, Dure tells you in one short message: what
happened, the pull requests its answer names, and the answer's first
paragraph. `dure runs response CHILD` prints the whole answer, and the message
says how to read the child. One that waits for an approval or an answer says
who can give it: `dure send` can't (`dure skills get dure run`).

Each outcome is told once, and three things are not told: the stop of a child
at rest whose last turn you already heard of, a stop you ordered yourself, and
the up to ten minutes in which account recovery moves a child at its limit to
another account. `dure wait --children next` still counts such a stop.
Messages wait while you can't take one. An older backend tells a Chat parent
nothing: there, wait with `dure wait --children`.

A child that talks a lot finishes many turns. `dure run --notify attention`,
or later `dure runs notify CHILD attention`, leaves out finished turns and the
stop of a child at rest; `none` leaves out everything.

## A child at its limit

A child that stopped at its provider's usage or rate limit says so, with when
the limit resets if that is known, and whether recovery continues it by itself
then; `dure ls` shows that wait under `CONTINUES`. If recovery doesn't
continue it, send it work once the limit has reset, or move it to another
account first with `dure runs switch-account`.

## Its pull request

Links in a child's answer are what the child says. What GitHub says comes from
the backend, through its host's `gh` sign-in: `dure runs list` shows the state
of the pull request on a child's own branch, or on one the agent
claimed with `dure claim`, and, while it is open, its checks;
`dure runs show` gives the link, the times and the failed checks. A merge on a
claimed branch never removes an agent.
`dure runs follow-pr NAME on` makes Dure tell that agent about failed checks,
once for each failing commit, and about reviews that ask for changes or leave
comments. That message gives it no leave to push, publish, answer or merge.

`dure projects reader PROJECT AGENT` asks that agent automatically once checks pass
or two observations at least five minutes apart show no checks, for files owned
in the base branch's CODEOWNERS (all files if absent, and `*` only without narrower
patterns). Omit AGENT to see the reader, queue and paths, or use `--off` to stop new requests.

Run `dure runs review AGENT NUMBER --reader READER` before merging, and change
`--reader` if the first reader hasn't answered. The reader answers in its own
local Chat or terminal with `dure runs answer ID yes` or
`dure runs answer ID not-yet "REASON"`, and can change the answer. Review exits 0
only for the full commit it prints as approved, or for a clean merge of the same
base branch that Git can verify. An agent using your GitHub login can merge outside Dure.

## Under another agent, under another name

`dure runs parent CHILD... --parent AGENT` lists an agent under another one of
its project, as **Move under** does in Work. `--no-parent` puts it at the top
level, keeping notices with the last parent. `--run-parent` restores the
starting parent. Child waits, results and open questions follow the move.
Only the current parent can move a worker to an agent it started or handed
work to, or back. A person can move any worker. Earlier moves only list it.
A move changes only the listing on an older backend, across computers, or
when there is no Run parent. The command says when results stay put.

`dure runs rename AGENT "NAME"` gives an agent a name in plain words. Its
handle and Agent ID still select it, and only a person changes a name a person
gave.

Being a parent grants nothing more, and stopping a parent stops none of its
children: after `dure stop PARENT --keep` they go on, and their results wait
in its inbox.

## Parent and lifetime

A result wakes a terminal parent through its inbox. A Chat parent gets it
as its next input. An explicit parent belongs to the same backend. Use the app's
name or ID, or Session and workspace IDs from `dure ls` (6+ characters each).
The backend records the parent agent with its current Session even after
a rehost. Older backends record what you gave.

`dure runs lifecycle CHILD ephemeral|persistent` changes cleanup. Even
automatic removal keeps the workspace, worktree and conversation history.
