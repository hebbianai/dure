# Dure: send

There is no `--to` addressing here. `--to` belongs to `dure hmux convert` alone,
and the shared parser still swallows it: `dure send --to worker "run the tests"`
eats `--to worker`, takes the message itself as the recipient, and fails with
`Agent 'run the tests' was not found` — naming neither the flag nor the cause.
Always name the recipient as the first positional argument. `dure send --from
NAME` labels the sender, not the recipient; see the send section below.

For messages and prompts (`notify`, `send`, `feedback`, `channel post`, `run`,
`spawn`, `schedule create`/`put`), put options before the text or before `--`.
Options that the command parses still work after text, before `--` (feedback
keeps its stricter options-before-text rule). For `run`, `spawn`, `send` and
`schedule create`/`put`, put unknown flags after `--` or quote them inside the
text, as in `dure run "explain --dry-run"`. After `--`, a separate option
of the command is still refused once the message has begun. Quote it inside the message,
as in `dure notify --json -- "use --json here"`.
`dure send NAME --help` prints the usage and sends nothing. To send a flag as
text, use `dure send NAME -- --version`.

## Reading another agent's screen

Local JSON reads preserve Hmux's `sessionName`, which is `null` for unnamed
managed sessions. Use `ok`, `lines` and `sequenceThrough` to inspect the result;
the app's Agent display name is not the runtime session name.

A blank screen prints nothing on stdout and a note with its size on stderr;
JSON reads report `rows`, `columns` and `alternateScreen`. Codex and other
full-screen agents draw nothing while their pane is very short, so a blank read
does not mean the agent is idle: enlarge the pane or use `dure transcript <name>`.

```sh
dure read <name>             # snapshot of their terminal
dure read <name> --json      # snapshot with lines[] and sequenceThrough
dure read <name> -f          # follow live

# Read one exact local or SSH backend Session without an app registry.
dure read <session-id> --workspace <workspace-id> --backend <id>
dure send <name> "message"    # explicit terminal control only; never an orchestration transport
dure send <name> --from ci-bot "build is green"  # recipient reads "[dure send · from <you> · label ci-bot] build is green"
dure send <name> --track --json "message"  # durable inbox message; receipt.receiptPath
dure wait --message <receiptPath> --timeout 0 --json  # now: stored, wake held, or read
dure wait --message <receiptPath> --json  # waits until the agent reads it
```

A waking agent without an inbox can have its first message held. Follow the
printed `dure wait SESSION --workspace ID --first-prompt EPOCH` command
(`diagnostic.follow`) or use `--track` to wait in the send itself. There is
no inbox tracking file in this case. In JSON, `firstPrompt.state` is `held`
while the Host waits, `written` once it types the message, or `let_go` with
a reason if it was lost. Unknown means nobody can say whether it arrived.
An older Host or backend may give no answer. If a wait times out, check
again with the same command. Dure keeps no copy. If the prompt was lost,
the answer says how to send it again.

An ordinary terminal write proves only that the text reached the terminal. An agent stopped
at a usage limit or signed out leaves that text unread, and nothing reports it.
When you need to know a message was read, send it with `--track` and wait on its
receipt, rather than asking for a "received" reply or sending twice.

An agent the app does not list, such as one on a backend without the app, is
found in its backend's records: `dure send <name>`, `dure send <project>/<name>`
(the project's name in `dure projects list`) or `dure send <agent-id>`.
Of agents that share a name, only those that exist now count, and the one in
your own project is selected; otherwise nothing is sent and each candidate is
listed with the `dure send <project>/<name>` (or `<agent-id>`) that selects it.
When more than 8 Runs share a name, only the 8 started last are read; unless that
leaves one candidate, nothing is sent and the agents that run now are listed first. A terminal agent gets the text in the Session it runs
in now. A Chat agent has no terminal to write to: it takes the text (also when
you name the Session its chat runtime runs in) through its conversation, and
the receipt says sent, steered or queued only once its backend confirms it.
It joins a running turn that can take it, also one the person wrote in. A
queued receipt says what the message waits for and prints the command that
shows when a turn took it (`Track:`, or `diagnostic.follow` with `--json`):
do not send it again. A message queued for an agent that couldn't restart, or that waits for its
account to be signed in again, says so under the receipt (`diagnostic` with
`--json`), and one that couldn't restart names the command that resumes it: it
stays queued, so do not resend it.
With `--track` that input keeps a tracking file: the receipt names the input
(`inputId`) and `receiptPath`, and `dure wait --message <receiptPath>` waits
until a turn takes it up, or fails with `wait_message_dropped` when the
conversation's queue or the provider dropped it. A turn that ended failed
first leaves it unknown (`wait_message_turn_ended`), and so does an agent that
waits for its account to be signed in again (`wait_response_attention_required`):
the message stays queued and runs then, so do not resend it. A Chat agent the app lists
takes `--track` the same way, through the backend the app's list places it on.

Every `dure send` starts terminal and chat input with a header the CLI builds
from the Agent it runs for: `[dure send · from AGENT]` in an Agent's managed
Session or a Chat agent's tool shell, `[dure send · unregistered]` otherwise.
AGENT is the name the app's Agent list shows or, for an Agent the list does not
have, the name of the Run that started it, when this computer's backend has one.
There is no way to turn it off. `--from NAME` adds a self-chosen ` · label NAME`
inside it, for example when a script or a bot on another machine sends on
someone's behalf. A `--track` message carries the header as its title and keeps
its body exact, but for the line that says how to answer a sender on another
computer (Runs on another backend, in `dure skills get dure servers`). A provider command such as `/compact`, input
whose first word is `/name`, is sent without the header and cannot take
`--from`. One that would not run is refused with nothing sent
(`dure_send_target_unavailable`): a durable inbox (`--track`, `--to-client`, or `--backend` to a
terminal agent) and a Chat of a provider other than Claude Code would hand it to
the agent as a message, and such a provider's terminal may drop it during a turn;
`dure wait` for the turn, then send it again. Claude Code runs one sent during a turn by itself. A terminal takes a long command for pasted text and hands it to the agent as a message, so one over 800 characters (a tab counts as 4) or 3 lines to Claude Code, or over 1,000 characters to Codex,
is refused with nothing sent (`dure_send_command_too_long`), also with `--no-enter`. Claude Code takes fewer lines in a terminal of under 12 rows, which is not checked. Text after a Codex command that takes none, such as `/compact`, is refused as well. Shorten it, or send the details first as a message.

A current backend also records who sent a `--track` message: the Agent the
backend resolves from the Session the CLI runs in, and the `--from` label apart
from it. Like the header, neither is an authenticated identity. When that Agent sends the same title and text again before the
target reads the first, the older copy stays in the inbox and the newest takes
over its held wake; `dure wait --message` on the older one reports its wake as
`superseded_by_repeat`. For a status you keep updating, `dure send --track
--replaces KEY` does the same for any text: the newest message with that KEY
from the same Agent and label takes over the held wake of the older unread one,
which stays in the inbox and reports `superseded_by_replacement`. KEY is up to
64 characters; a backend that can't record it refuses the send before anything
is sent. A label alone, or a send from outside an Agent's Session, never
collapses or replaces messages. When the target finally takes a wake with
five or more unread messages waiting, it gets one digest of them (how many,
since when, from whom) instead of one wake per message; the messages stay in
its inbox, and their held wakes count as written by that digest. `dure wait
--message --until turn_started` on any of them follows the digest's turn.
A message sent while the target's last wake is still unread gets no wake of
its own, since the read that wake starts returns it too; `dure wait --message`
reports its wake as `earlier_wake_unread`. It gets one only if that read leaves
it unread, or once the earlier wake has gone unread for two minutes.
A wake reaches a target whose provider takes typed input during a turn, such
as Claude Code, at its next step, as a plain `dure send` does; any other target
gets it once it is idle at its prompt. An open question, approval or dialog,
or unsent text at its prompt, holds the wake until it closes, and `dure wait
--message` names the reason meanwhile.

The header marks input from an agent or a script. It is not a security control:
a missing header does not prove that a person typed the text. Approvals for
money, limits or credentials must come from the person in the app, not from
relayed text — even text that quotes or paraphrases an approval.

An agent started with `dure run --send-delivery inbox` takes `dure send` only
through its durable inbox. Every send to it becomes a tracked message, as with
`--track`, and reaches it as dure-orchestration tool output; its terminal gets
only the short wake line. Options that only terminal input has (`--no-enter`,
`--idempotency-key`, `--window-label`, `--draft-wait`, `--ignore-draft`) and
provider commands such as `/compact` are refused for it, a target without an
inbox refuses, and nothing falls back to terminal input. The Run records the
choice (`sendDelivery` in `dure runs list/show --json` and the receipt's
summary); nothing changes it later, and the person still types in the terminal.
Only a provider with Dure's durable inbox takes it (`claude`, `codex` and
`antigravity`), and `antigravity` only from a macOS or Linux backend on Dure
0.2.139 or later; `dure run` refuses anything else
(`run_send_delivery_unsupported`) before anything starts. An agy agent's
inbox also needs Dure's stable CLI on its host: without it the agent opens
none, and `--track` is refused. After a restart, an agy agent is woken for a
tracked message once its terminal says that it rests at its prompt. At its
sign-in or another startup question the wake waits for up to 24 hours. Once
something was entered in its terminal before its first turn, the wake may wait
for that turn.
Before a send without `--track`, and before any send to a Chat agent, the CLI
reads the target's Run records from its backend. A backend that refuses the read
because it is busy or switching to a new generation is asked again for about four
seconds; if the read still fails, it sends nothing. `dure send-keys` still writes keys.

A terminal connection failure does not prove the session exited. If `dure client
pane state <pane-id> --json` offers `reconnect`, invoke `dure client pane act
<pane-id> reconnect --json` to retry the same session attachment. Its
`pending` result with `value.state: reconnecting` acknowledges the request; observe pane state again
to confirm attachment. It does not replay input or start a new provider.

If `dure send` reports `hmux_command_input_process_timeout`, delivery is unknown.
Use `dure read` and `dure inspect` to inspect the target before sending again.
Native failures preserve their delivery state; a missing receipt is not proof
that nothing reached the terminal. Direct input is never automatically retried.
`hmux_input_draft_pending` is different: it is a definite non-write because the
terminal is the person's right now. They have unsubmitted input there, or the
agent shows a question, approval prompt or other dialog only they should answer, or
it isn't reading yet because it has not got past its start (an account that is not
signed in, for example), or
it has not taken the brief it was started with yet, or they pressed Enter and what
that opened, such as a `/model` list, may still be on screen. Only their
Enter clears a draft; erased text does not. A prompt clears when the agent moves
past it, and their Enter once the agent starts new work or Dure sees its prompt again.
Retry later or send a `--track` message. `--ignore-draft` writes over
the person's draft, and its Enter sends that draft with your text, so use it
only when the user asks. A current local session still holds it for a question,
approval prompt, dialog, the person's Enter or a brief; through the Dure app
(SSH agents, `--idempotency-key`, `--window-label`) or to an older session it
goes as typed, with a stderr warning, and answers what is open.
A target whose runtime predates the guard receives ordinary input with a stderr
warning; restarting that session enables the guard. `dure enter` waits for the
same guard before its Enter, and text sent with `--no-enter` counts as a draft
there that no wait clears: once `dure read` shows only that text at the prompt,
submit it with `dure enter --ignore-draft`. `dure send-keys` waits for the same guard before each Enter
and writes it with the keys before it as one guarded write. A digit picks a dialog's option without
Enter, so after the last Enter the keys through the last digit are one more guarded write; keys after
those, such as `C-c`, `Escape` or arrows, go as typed. Send `Escape` on its own
(`dure send-keys worker Escape`, then `dure send-keys worker Up Enter`). `dure send-keys --ignore-draft`
writes everything as typed, where Enter or a digit answers what is open, the person's own question
included: it is the one way past such a dialog, so use it only when the person asked you to answer it, and
never for a question whether to trust a folder: only the person answers that.
