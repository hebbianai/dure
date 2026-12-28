# Dure: children

## Parent and child Runs

A Run started by `dure run` from inside an agent's Dure terminal pane records
that agent's exact Session as its parent, on the local backend. The receipt's
`summary.parent` and `dure runs list/show --json` (`parent`) show the link.
Started from a Chat agent's tool shell, where the chat runtime sets
`DURE_AGENT_ID` (Claude and Codex), the Run records that Agent instead
(`summary.parentAgent`, `parentAgent` in the Run list;
`agent_spawn.parent_agent.v1`), and `dure wait --children` from the same shell
finds those Runs.
A backend with `agent_spawn.parent_claim.v1` records the parent Agent
(`parentAgent`) beside its Session (`parent`) from its own bindings: the
Session the Agent runs in now, even if the app hasn't shown a rehost yet, and
for a pane's Session the one Agent bound to it. Child results then follow the
Agent to its current Session.
`--no-parent` starts an unlinked Run; `--parent AGENT` links it to another agent
on the same backend by name, Agent ID or Session ID — a Chat agent by its Agent
ID — and `--parent SESSION_ID --parent-workspace ID` needs no app. An explicit
parent the backend can't record is refused before anything starts; the
automatic link is skipped on such a backend. `dure spawn preview` records its
parent the same way and takes the same flags.

An agent that exists without that link, such as a Run started before parents
were recorded or an agent imported or started from the app, goes under another
agent of its project with `dure runs parent CHILD... --parent AGENT`, as the
Work view's **Move under** does; `--no-parent` puts it at the top level, also
out from under a recorded parent, and `--run-parent` puts it back under that
parent. Both sides are named as for `--parent`, or by exact Agent ID. The
backend that runs them records the choice (`agent_manager.v1`), so it works
while the app is closed and the app and the phone show it. The Work view places
only agents the app lists: for a side the app's Agent list does not hold, such
as an agent a schedule started, the command says so (`listed: false` in
`--json`) and prints the `dure runs open` command that opens it in a Space.
`dure runs show` prints who manages an agent now. With `--backend SERVER`, a
server's agent also goes under an agent of this computer
(`agent_manager.servers.v1`): only this computer keeps that, and it only changes
where the agent is listed. Any other manager on another backend is refused, as
are the agent itself and a manager below it; on one backend, the CLI refuses a
manager in another project when the app's Agent list names both. Its Run keeps
the parent it was started with, which `dure wait --children` and child result
Messages follow.

`dure runs rename AGENT "NAME"` gives an agent a name in plain words, in any
language and up to 60 characters. The backend keeps it (`agent_name.v1`), and
`dure runs list` and `dure runs show` print it. Its worktree, branch, handle
and Agent ID stay as they were, and the handle and ID still select it. Only a
person changes a name a person gave; a rename from an agent's own shell is that
agent's. The app shows the same name, and a name given there is the backend's too.

```sh
dure run --worktree fix-12 "fix #12"
dure run --worktree fix-13 "fix #13"
dure wait --children all --timeout 900 --json   # every child settled
dure wait --children any --json                 # first child settled
dure wait --children next --after CURSOR --json # next child to settle anew
```

The launch receipt stays as it was at send time. For a held first prompt,
`dure runs list` and `dure wait --children` add `firstPrompt` to the child.
A child that needs a person, even for sign-in at startup, asks for attention.
A lost prompt counts as `launch_failed` while the agent is waiting for work.
The parent hears about the loss once. After a second send the wait follows
the work until a turn finishes, a question opens or the agent ends.
The answer still names the lost prompt. If someone typed first, the turn
may belong to what they typed.

Do independent work first unless it would slow the work in progress.
Set a time to expect news. If it passes, check the cause once and clear it
or name the decision needed and who can make it.

A child settles when it finished a turn and is idle, needs input or approval,
exited, or its launch failed or stopped short. `observation.children` lists each
child with `state` (`turn_completed`, `attention_required`, `exited`,
`launch_failed`, `launch_incomplete`, `working`, `launching`, `unobservable`);
`attention` says what an `attention_required` child waits on (`input_required`,
`dialog_open`, `held_prompts`, `approval_required` or `error`). A backend with
`agent_spawn.children.v1` lists the children and says where each stands, by the
same rule as the result Messages below; on an older backend `dure wait` reads
each child itself. A backend that names each outcome adds `outcomeId`, which
changes exactly when the child reaches another one.
Exit 0 met, 1 met but a child it returns for needs action, 2 unknown (no linked
children, or the rest can't be observed), 124 deadline. An idle child that has
finished a turn stays settled, so `any` returns at once while one is. `next`
returns only when a child reaches an outcome the wait hasn't seen (a finished
turn, question, approval, error or exit). Every result carries
`observation.cursor`; pass it as `--after` so the next wait starts from that
result and a child that settled in between counts. Without `outcomeId`, a
child counts again once the wait saw it working, and a second question or
approval in the same turn counts only then. To follow one child,
`dure wait AGENT_ID` follows it on either runtime and, without the app, finds it
by its Run record. A chat-runtime child
is read through its committed conversation: a finished turn is named by
`turnCompletedSequence`, its position in the conversation, where a terminal
child reports `turnCompletedCount`. A backend without
`agent_spawn.conversation_observation.v1` reports chat-runtime children
`unobservable`; read them with `dure transcript AGENT_ID`. Links grant nothing:
stopping a parent does not stop its children yet.

The parent also hears from its children without waiting, on the terminal or the
chat runtime. Each time a child finishes a turn and is idle, needs input or
approval, stops on an error, exits or is stopped, the backend opens one inbox
Message on the parent's Session and wakes it, as `dure send --track` does
(`agent_spawn.child_result_delivery.v1`). Its title says what happened (`fix-12
finished a turn`, `fix-12 needs approval`, `fix-12 exited`). A chat child whose
session ended is `fix-12's session ended`, and `exited` in `dure wait
--children`, until `dure runs resume AGENT_ID --confirm-restart` starts it
again; it reports as before after that. A finished
turn or exit lists any GitHub pull request links in the child's answer and
quotes the answer's first paragraph (about 500 bytes). When there is more,
`dure runs response AGENT_ID` prints the whole answer
(`agent_runtime.final_response.read.v1`): from the provider's history for a
terminal child, from the conversation for a chat child, also after the child
stopped. Every Message names the child's Agent and Run and how to read it
(`dure read` for a terminal child, `dure transcript AGENT_ID` for a chat child).
One that waits for an approval or an answer says who can give it: `dure send`
doesn't. What a headless Run can do about approvals is in `dure skills get dure run`.
Read it with the installed dure-orchestration tools. Each outcome is sent once,
also across a backend restart. Only a parent whose managed Session is still
running and enrolled in the inbox receives Messages; a parent that restarted
into a new Session is not covered yet.

Stopping a child at rest after a turn the parent already heard, or when the
parent itself ordered the stop, sends no second notice. The stop still appears
in `dure runs show` and counts as a new outcome for `dure wait --children next`.
A stop during work, with an open question or approval, or by someone else
before the parent heard that turn still reaches the parent under the Run's
notification policy.

Links in an answer are what the child says. What GitHub says comes from the
backend. With its host's `gh` sign-in, it watches a Run's own branch for up to
30 days and records when a pull request opened, closed, reopened or merged.
Checks first appear when they pass or fail on an open pull request. Dure
keeps the last result and its commit until it sees another result or sees
checks running again. A push with no check rollup adds no event.
After all pull requests close without merging, it checks every ten minutes
for up to seven days after the last close. `dure runs list` shows the latest
state and, while open, the checks in the `PULL REQUEST` column. `dure runs show`
gives the link and times. While the pull request is open, it also shows the
checked commit and links to failed checks. `--json` keeps `pullRequests[].checks`
even after a close or merge. A repository the backend can't ask about gets
one line saying why.

Run `dure runs review AGENT NUMBER --reader READER` before merging and change
`--reader` if the first reader hasn't answered. The reader can give or change its
answer in its own local Chat or terminal with `dure runs answer ID yes` or
`dure runs answer ID not-yet "REASON"`. Review prints the full approved commit
and exits 0 only for that commit or a clean merge of the same base branch that
Git can verify, but an agent with your GitHub login can bypass Dure.

Use `dure runs follow-pr NAME` to see the agent's branch, open pull requests
and whether following is on. It starts off. Add `on` to start, even before a
pull request opens, or `off` to stop and cancel waiting messages. The agent
needs its own branch. Dure skips the default branch once GitHub identifies it.
`follow-checks` is another name for the same switch. Older backends follow
checks only (`reviewsSupported: false` in the command's JSON).

Dure reports failed checks once per commit, including a failure that still
stands when you turn following on. A new commit or a change in checks cancels
a waiting failure. If that failure returns, Dure can send it again.
Dure sends links to reviews by people who can push to the repository when
they ask for changes or leave comments. It skips the pull request author and
the GitHub account Dure uses. Check other reviews in `dure runs show NAME`.
Bot reviews appear there and never wake the agent.
Dure groups new feedback from the ten latest reviews and up to ten reviewers’
latest approvals or requests for changes. When you turn following on, it
includes each reviewer’s latest standing request for changes. After that,
Dure reports each new request, even from the same person. A later approval
by that person cancels their waiting requests. A comment or a push leaves
them in place. Dismissing a review cancels its waiting message and those of
that person’s earlier requests. Closing or merging the pull request ends
both kinds of delivery.
A message you cancel stays cancelled. While GitHub cannot answer, Dure
leaves queued messages in place and waits before sending anything new.
The message waits for the next turn and wakes a resting agent. It grants
no extra permission to push, publish, answer or merge. `dure runs show NAME`
says what was sent, what waits and when a person is needed (`run.followChecks` in
`--json`). If a terminal without an inbox may already have received the
text before a crash, Dure reports uncertainty and avoids typing it twice.

A child that stopped at its provider's usage or rate limit says so, with when the
limit resets if that is known. The parent hears nothing while account recovery
moves the child to another account, for up to ten minutes. Otherwise the Message
says whether recovery continues the child by itself after the reset. No second
Message follows when that wait ends early: `dure ls` shows it under `CONTINUES`
while it lasts. If recovery does not continue the child, send it work once the
limit has reset, or move it to another account first with
`dure runs switch-account`.

A chatty child, such as one that also talks to other agents, finishes many
turns. Choose which outcomes reach the parent with `dure run --notify MODE` or
later with `dure runs notify CHILD MODE`
(`agent_spawn.child_result_delivery.policy.v1`). The modes are:

- `all` (the default): every outcome.
- `attention`: input, approval, error, exit and stop, but no finished turns.
  The stop of a child that rests with nothing open is held back too.
- `none`: nothing.

`dure runs notify CHILD` with no mode shows the current one. A change applies
from the child's next reading. An outcome held back reaches the parent if a
later mode covers it while it is still the child's current outcome. Only a Run
with a parent has a mode. Without one, `--notify none` changes nothing and the
other modes are refused.

A parent on the chat runtime (a Run linked by `parentAgent`) gets the same text
in its conversation instead
(`agent_spawn.child_result_delivery.parent_agent.v1`). It never interrupts a
running turn: a running turn takes it at its next step. Otherwise it waits in
the conversation's queue, behind any input already there, and starts the
parent's next turn once no turn is running and no request waits for an answer.
A parent whose provider takes no input mid-turn gets it from the queue too. A
parent moved into its Terminal reads it in that Session's inbox, and a stopped
parent gets the child's newest outcome after it runs again. A backend without
that capability reports nothing to a chat parent; use `dure wait --children`
there.
