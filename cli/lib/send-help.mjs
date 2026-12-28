export const SEND_HELP = `dure send — Send text to an agent

Usage: dure send <name> [options] [--] <text...>
       dure send <name> --file PATH [options]
       dure send <name> --stdin [options]
       dure send <session-id> --workspace <workspace-id> [options] [--] <text...>
       dure send --backend <profile> <name> [options] [--] <text...>
       dure send --to-client <agent> [--client ID] [--wait-for-room DURATION] [--json] [--] <text...>
       dure send --to-client --parent [--wait-for-room DURATION] [--json] [--] <text...>
       dure send --to-client --via <profile> <agent-id> [--client ID] [--wait-for-room DURATION] [--json] [--] <text...>
       dure send --to-client --status <entry-id> [--json]

Options:
  --file PATH            Read exact UTF-8 text from a regular file (up to 64 KiB)
  --stdin                Read exact UTF-8 text from stdin until EOF (up to 64 KiB)
                         Terminal and chat input stay within 64 KiB including the header
  --workspace ID         Exact local managed Session scope, independent of the app registry
  --no-enter             Insert text without submitting; edit the chat draft
  --draft-wait SECONDS   Wait up to SECONDS (0-60, default 30) for unsubmitted user input to clear
  --ignore-draft         Write over unsubmitted user input (Enter sends it with the text); a current
                         local session still holds it for an open question, prompt or dialog,
                         or what the user's Enter opened
  --track                Send through the durable inbox, or a Chat agent's conversation; retain
                         a private message tracking file
  --from NAME            Add a self-chosen label to the dure send header (up to 64 characters)
  --replaces KEY         Let this tracked message replace your older unread one with the same
                         KEY (up to 64 characters), such as a status you keep updating
  --backend PROFILE      Send a tracked message to an Agent on that backend, found in its records
  --json                 Print the delivery receipt, or the failure, as JSON without prompt text
  --to-client AGENT      Leave the message for AGENT on a computer that uses this backend
  --to-client --parent   Leave it for the agent of a computer that started this one
  --to-client --via P ID Leave it for a computer to relay to Agent ID on its profile P
  --to-client --status E Say what became of the message left as entry E; sends nothing
  --client ID            Another computer than the one whose agent started this one, or one
                         of several that take messages from this backend, by its ID or the
                         first 6 or more characters of it
  --wait-for-room DUR    With --to-client, retry about every 30s while the outbox is full, up to
                         DUR (e.g. 30m, at most 2h); run in the background so it does not hold
                         your shell
  --window-label LABEL   Select the app window for terminal input or a Chat draft
  --idempotency-key KEY   Reuse a key for the same message in a Chat or through the app broker
  -h, --help             Show this help and send nothing, also after the recipient
  --                     Stop parsing options

The recipient may be an agent name, project/name, Agent ID (such as the sender an inbox
message names), exact local managed Session ID, or the ID of a pane that shows the
Agent (from dure client observe), mounted or not.
A name that Agents in several projects share selects the one in the sending Agent's
own project when exactly one there has it; otherwise nothing is sent and the
candidates are listed. The receipt names the Agent as project/name.
Unregistered Sessions are inspected through Hmux and input is fenced to that generation.
An Agent that the app's list does not name, such as one on a backend without the app, is
found in its backend's own records by Run name, project/name (the project's name as dure
projects list shows it), Agent ID or Run operation ID. Of the Runs that share a name, only
Agents that exist now count, and the rule above for a name several projects share applies.
When more than 8 Runs share a name, only the 8 started last are read. Unless that leaves
one candidate, nothing is sent and the candidates are listed, the ones that run now first.
A terminal Agent takes the text in the Session its backend runs it in now. A Chat agent, also named by the Session its chat runtime runs in, takes it in its
conversation through its backend, never in that runtime's terminal, and the receipt reports
sent, steered or queued only when the backend confirms it. For a Chat the app lists,
--no-enter edits a draft in the app and --window-label can select its window. One whose
list entry lacks its backend or conversation is read once by its Agent ID on the backend
the list places it on (the app's own when it names none), and a submitted message goes
there only if that backend runs it in a chat; a conversation the entry names must still
be its current one.
An agent that hibernated, in a terminal or in a chat, is woken by its backend for the
message, with or without --track, and has it once it runs. An account at its usage limit
wakes no terminal agent: the error says until when. Neither does an older backend, a
Cursor terminal, a provider command such as /compact, or a message with
--no-enter, --window-label or --idempotency-key. If the agent is not woken, nothing is
sent and the error names why and what to do next. A stopped Agent is refused. A repeated
send with the same --idempotency-key is not delivered twice.
A lookup that Hmux cannot finish, or whose Host does not answer in time, is tried up to
three times; if it still fails nothing is written and the same command can be retried.
Use --workspace to disambiguate. Remote input requires a registered Agent or --backend.
When a local Agent's registered Session has exited after a restart or account switch, or,
for terminal input, Hmux reports its Host unreachable (hmux_endpoint_unavailable) with
nothing written, send asks the backend for the Agent's current Session and delivers there
once; a note on stderr names both Sessions and --json reports the Session used in target.
Without a current Session nothing is sent, and the error names the registration and the
Session the name matched. If the backend could not be read (dure_send_target_unreadable),
or has the Agent restarting, in a chat, or resting where no message wakes it (dure_send_target_unavailable), it says
so and what to do next, such as the send that reaches its conversation with --backend. Otherwise (dure_send_session_exited or dure_send_session_unreachable)
it names Agents the app's list records on the same conversation and Agents with similar
names; it does not show whether any of them runs now.
Options may follow the message before --. After --, a separate own option
following message text is refused; put options before -- or quote them inside the message.
Unknown flags are refused before -- unless quoted inside the message.
Choose exactly one text source. Newlines and whitespace in file/stdin are preserved.
Enter is sent by default; use --no-enter to insert without submitting.
Terminal input never merges into text the user has typed but not submitted: text and
Enter are one Host transaction, written only while the target has no such draft. A send
waits up to --draft-wait for the draft to clear; if it remains the send fails with
hmux_input_draft_pending and nothing written. The draft clears when the user submits it or
erases every typed character with Backspace; input Dure cannot count (completion, history
recall, a word erase) stays a draft until Enter. The message sent before yours holds the
guard as well, until the agent has taken it: mostly at once, at most some seconds. If the
agent dropped its Enter, as Claude Code does while it reads pictures the message names, a
current session presses Enter for it again. A message that stands there even then shows in
dure ls as waiting, and after five minutes the agent's lead hears of it. The guard also holds while the agent
reports a question or approval prompt it has not moved past, shows a dialog its program
reports open or a first-run question it asks before it starts, has not got past its start
(as when its account is not signed in), or has not taken the brief it was started with, so a message never becomes the answer only the user should give and
never goes before that brief. After the user's Enter it holds until the agent starts new work
or Dure sees its prompt again, as that Enter may have opened a list or panel (such as /model).
Retry later or use --track. --ignore-draft writes over the user's draft, and its Enter sends
that draft with the text, so use it only when the user asks. A current local session still
holds it up to --draft-wait for a question, approval prompt, dialog, the user's Enter or a
brief, and never takes it as their answer; through the Dure app (SSH agents,
--idempotency-key, --window-label) or to a session started before guarded writes over a
draft it goes as typed, with a warning, and answers what is open. To answer a dialog
for the user when they ask, use dure send-keys --ignore-draft. A session started before
the guard existed receives ordinary input, with a warning on stderr; restart that session
to guard it. A session started before the guard covered program dialogs, or the user's
Enter, doesn't wait for them, and one started before guarded writes over a draft takes
--ignore-draft as ordinary input, with a warning; restart it after updating Dure. A
program stopped while it reports a dialog can leave that report standing in a shell
without prompt marks, which holds every guarded send, with --ignore-draft too, until a
program reports again or the terminal resets; dure send-keys --ignore-draft still writes
keys then.
dure enter waits for the same guard before its Enter, and dure send-keys before each
Enter or digit, which it writes as one guarded write with the keys before it.
Every send starts with a header the CLI builds: "[dure send · from AGENT] " when it runs
for an Agent, in that Agent's managed Session or a Chat agent's tool shell, or
"[dure send · unregistered] " otherwise. AGENT is the name the app's Agent list shows or,
for an Agent the list does not have, the name of the Run that started it, when this
computer's backend has one.
There is no option to leave it off. --from adds " · label NAME" inside the header; NAME
is chosen by the sender. A tracked message carries the header as its title and keeps its
body exact, but for the line that says how to answer a sender on another computer (see
--backend). A provider command such as "/compact" (input whose first word is /name, as the
chat composer reads it) is sent exactly as written, without the header, and cannot take --from.
One that would not run is refused with nothing sent (dure_send_target_unavailable): to a
durable inbox (--track, --to-client, or --backend to a terminal agent), to a Chat of a
provider other than Claude Code, or to such a provider's terminal while a turn runs there,
which may drop it; send it again when the turn ends. With --idempotency-key a running turn
is not checked. Claude Code runs one sent during a turn by itself. A terminal takes a long
command for pasted text, a message: one over 800 characters (a tab counts as 4) or 3 lines
to Claude Code, or over 1,000 characters to Codex, is refused with nothing sent
(dure_send_command_too_long), also with --no-enter. Claude Code takes fewer lines in a
terminal of under 12 rows, which is not checked. So is text after a Codex command that takes
none, such as /compact. Shorten it, or send the details first as a message.
The header marks input that an agent or script sent through dure send. It is not a
security control: a missing header does not prove that a person typed the text. Approvals
for money, limits or credentials must come from the person in the app, not relayed text.
Tracked messages require a managed Session or a Chat agent, and support
'dure wait --message <receiptPath>'. A tracked message to a Chat agent is its conversation
input, headed as without --track and sent through the backend it runs on, which the app's
list names for an Agent it lists; nothing is sent when that backend cannot be reached or
the conversation there is not the one the list shows. Its receipt names the input
(inputId) and the tracking file, and 'dure wait --message' follows it until a turn takes it
up, or reports that it was dropped. What follows about the inbox applies to the others.
A current backend also records who sent a tracked message: the Agent the backend resolves
from the Session the CLI runs in, and the --from label apart from it. Like the header,
neither is an authenticated identity. When that
Agent sends the same title and text again before the target reads the first, the older
copy stays in the inbox and the newest takes over its held wake. --replaces KEY does the
same for any text: the newest message with that KEY from the same Agent and label takes
over the held wake of the older unread one, which stays in the inbox, still readable. It
needs a tracked message in an inbox, which a Chat agent's conversation is not, and a
backend that records replace keys; otherwise nothing is sent. A label alone, or a send
from outside an Agent's Session, never replaces.
Tracked send cannot be combined with --no-enter, --idempotency-key, --window-label,
--draft-wait or --ignore-draft. These options are for untracked input.
An Agent whose Run was started with 'dure run --send-delivery inbox' takes dure send only
through its durable inbox: every send to it is a tracked message, as with --track. Those
options and provider commands such as /compact are refused for it, a target
without an inbox refuses, a Chat agent also with --track, and nothing falls back to terminal
input. Before each send without --track, and each tracked send to a Chat agent, the CLI
reads the target's Run records from its backend. A backend that refuses the read because it
is busy or switching to a new generation is asked again for about four seconds; if the read
still fails, nothing is sent. The choice belongs to the Run and nothing changes it later.
dure send-keys still writes keys to a terminal.
When the target's wake is held (unsubmitted input or a turn in progress), the output says
why; --json reports it as diagnostic. The message stays in the inbox; do not resend.
When the backend refuses a tracked message or does not answer in time, the send reads it
back once and never resubmits it: a message the backend stored is reported accepted. A
refused message it never stored fails with message_submission_refused, names the refusal
code and keeps no tracking file, and can be sent again. Any other outcome stays unknown,
since a backend that did not answer may still store the message; read its state with
'dure wait --message <receiptPath> --timeout 0' and do not resend.
Terminal receipts prove bytes were written to the PTY, not provider acceptance.
--backend PROFILE sends to an Agent on the backend that profile reaches, found in that
backend's own records as above and never in the app's list, and the message is tracked,
as with --track. From an agent of this computer to an Agent on a remote backend whose
agents may message this computer's agents, named with --backend or placed there by the
app's list, the header names the sender as dure send --to-client reaches it there,
'<Agent ID> on client <computer ID>', and the message ends with the line that answers it
from there: "Answer: \`dure send <first 8 characters of the Agent ID> <text>\`" when dure
there and this computer's backend both find an agent by that beginning, else "To answer it,
run \`dure send --to-client <Agent ID> --client <computer ID> <text>\`." When this
computer's backend says that messages from agents there are off, the line is left out,
and the sender is told on stderr that answers can't reach it until the person here runs
dure profiles messages <ID> on; a line that would take the message over 64 KiB is left
out too, and stderr quotes it. Once that backend took the message, this
computer records that the agent wrote there, so that while the person here consents with
scope introduced (dure profiles messages), answers from that backend reach it. --replaces
works only on this computer's own backend.
--to-client, as the first option, leaves a plain-text message (up to 16 KiB) for an agent
on a computer that uses this backend, named as on that computer (an Agent ID or a name). It waits in this
backend until that computer reads it over the backend profile it holds and puts it in its
agent's inbox, which it does only while its person lets this backend's agents message
theirs (dure profiles messages there). The backend names the sending agent itself, from
the agent this command runs in, so it works only inside an agent of this backend. An agent
that an agent of a computer started here (dure run --backend there) sends to that computer,
and --to-client --parent sends to that agent itself, by its Agent ID. Otherwise the message
goes to the one computer that reads this backend, and with several, --client names one.
Without --to-client, an Agent ID or its beginning that names nothing here goes the same way.
--to-client --via PROFILE AGENT_ID leaves it for that computer to relay to the agent with
that Agent ID on another backend it reaches by PROFILE (names there aren't looked up). When a
computer that doesn't relay reads, this backend settles it unsupported. Nothing is written
to a terminal.
The receipt of --to-client says, when others wait too, how many messages wait in this backend
for the agent as you named it and how old the oldest is, and gives the command that looks the message up:
--to-client --status ENTRY_ID says whether it is waiting, was delivered, or was not. Inside
the agent that sent it, the first 6 or more characters of the ID do. It never says why: that
is the computer's to know. For one that was not delivered it lists the sends to try instead,
the same whatever the reason (nextStep with --json). A settled message is forgotten within 7 days. A send refused
because too many wait says which limit that is, what waits there and when that computer last read. With
--wait-for-room DURATION (such as 30m, at most 2h), --to-client retries about every 30s while the outbox is full
(client_outbox_full), ending at once on any other refusal or lost reply; run it in the background so it does not hold
your shell.
A target whose dure ls ACTIVITY shows error:usage_limit or error:rate_limit
stopped at its provider's limit: a message sent before the limit resets starts a
turn that stops the same way. On current Hosts a tracked message waits instead
while this machine's usage readings show that limit has not reset: its wake is
held until the reset, until someone types into the agent's terminal or until its
conversation continues, and is delivered within minutes after that. Without such
a message the reset alone does not wake the agent.
The provider owns whether Enter submits immediately or queues terminal input.
Nothing reports later whether the agent read terminal input: a provider stopped at a
usage limit or signed out leaves it unread. When you need to know, send with --track;
'dure wait --message <receiptPath> --timeout 0' then reports the message queued, its
wake held, or read, and without --timeout 0 it waits until the agent reads it.
Chat messages go to the conversation on its backend even when the app lists the Agent.
Only a draft needs the app. Its receipt says drafted.
A receipt that says queued also says what the message waits for, and prints the command that shows when
a turn took it (Track:); do not send it again. --json gives both as diagnostic.message and
diagnostic.follow. If a Chat provider has exited, the conversation can queue the message and restart it;
the receipt says when it couldn't restart or waits for its sign-in. A message queued for a Chat agent that hibernated wakes it on a current backend.
With --no-enter, review the structured chat draft and use Send when ready.
Errors go to stderr with non-zero exit status; uncertain delivery is not retried, only
checked: a Chat send asks again for the same message, which never arrives twice. With
--json a failure is also one dure.send/v1 report on stdout, with ok false and error.code,
error.message and error.deliveryState: not_sent when nothing reached the target, so the
same send may be repeated once its cause is resolved, or outcome_unknown when it may have,
so read the target before sending again. A backend failure behind it is error.cause; its
disposition retry_same says the backend expects the same request to succeed later.
A process watchdog timeout has deliveryState=outcome_unknown. Read and inspect the
target before retrying; a missing receipt does not prove the message was not sent.
For app connection failures, use dure diagnostics --json in the same channel.
Its recovery checks distinguish app availability from backend and session health.
`;
