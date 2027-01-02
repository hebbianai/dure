export const SEND_HELP = `dure send   Send text to an agent

Usage: dure send <name> [options] [--] <text...>
       dure send worker --file brief.md
       dure send worker --track "The build passed"

Choose one source
  --file PATH   Read a regular UTF-8 file exactly, including whitespace.
  --stdin       Read piped UTF-8 exactly to EOF. Otherwise give the text as words.
  --            End options. Put options before --, even if they follow the text.
                Quote flags inside a message or put a leading flag after --.
                A separate option after both -- and the text is refused.
  -h, --help    Show help without sending, even after the name.
Use at most 64 KiB, including the header for terminal and Chat input.

Choose the recipient
  Give a name, project/name, Agent ID, Run operation ID, local Session ID
  or pane ID from dure client observe. For a shared name, Dure prefers a
  single match in your project. If it lists candidates, pick one by ID.
  For a remote agent use its registered name or select a backend.
  --workspace ID   Pair with a local Session ID from dure ls to bypass the app list.
  --deadline-ms N  Allow N ms per exact Session lookup (default 2500, max 10000).
  --backend PROFILE  Send a tracked message on that server, e.g.
                   dure send --backend build worker "Ready". See dure profiles list.
  A message can wake a resting agent, with or without --track. A stopped
  agent refuses it. If the agent cannot wake, follow the printed next step.

Send and check
  By default Dure types the text and Enter in the current terminal or sends
  it to the Chat conversation. A terminal receipt proves only that Dure wrote
  to the PTY. The provider may queue or ignore it. There is no read receipt.
  --urgent       Wake the recipient now, also when it holds messages for a digest. Use it only for what it must act on before then.
  --quiet        Store in the inbox without waking. Both track; choose one.
  --track        Send through the inbox or Chat and keep a tracking file.
                 Leave a message without typing into a busy terminal.
  --replaces KEY With --track in a local inbox, wake for the newest unread
                 update from you with this key and label. Older copies stay.
  --from NAME    Add " · label NAME" to the header (NAME and KEY: up to 64 chars).
  --json         Print the receipt or failure on stdout without message text.

  Tracking needs a managed Session or Chat. Use Drafts options only without
  tracking, and omit --deadline-ms when tracking. An agent started with
  dure run --send-delivery inbox always tracks and never falls back to typing.
  A draft, turn or known limit can hold the wake; the message stays in the inbox.
  A waking terminal without an inbox may hold the first prompt instead. Either
  way, follow the printed dure wait command.
  Chat can start (sent), join (steered) or queue a turn, even with --track. An
  inbox can also wake a provider during a turn. Check dure ls; if working, run
  dure wait NAME to confirm the turn ended first. At a limit or while signed
  out, input may sit unread.

  Use the printed Track command or receipt.receiptPath from --json.
  A failed send may give error.receiptPath instead. In dure.send/v1 JSON,
  timeline reports queued, wake (triggered/queued/held/uncertain/pending/untracked),
  woke and read timestamps.
    dure wait --message PATH              Wait for a read or a Chat turn to take it.
    dure wait --message PATH --timeout 0  Check once, with the delivery timeline.
    dure wait --message PATH --unread-limit 15m  Alert (exit 1) if unread past the limit.
  Message accepted means stored. Read means the agent observed the inbox
  message or a Chat turn took it up. Neither proves understanding or completion.

If delivery is uncertain
  Never resend a queued, held or uncertain message; a timeout or missing
  receipt can mean it arrived. Check the tracking file, dure read NAME /
  dure inspect SESSION, dure transcript NAME (Chat), or --status below.
  Errors go to stderr with a nonzero exit. In dure.send/v1 JSON, ok is false
  and error.deliveryState is outcome_unknown when arrival is uncertain.
  Retry only after not_sent or confirmation it never arrived, after fixing the
  cause. Dure checks uncertain tracked sends and lost Chat replies without
  resubmitting. For app connection errors run dure diagnostics --json.

Drafts and questions (untracked input)
  --no-enter     Insert without submitting. For a Chat listed in the app,
                 review the draft there and choose Send.
  --window-label LABEL  Choose the app window for terminal input or a Chat draft.
  --idempotency-key KEY  Reuse the key to avoid duplicating Chat or app input.
  --draft-wait SECONDS  Wait 0 to 60 seconds (default 30) for the user's draft,
                 an open prompt or an earlier message to clear. Try later or track.
  --ignore-draft  Write over a draft only on request. Enter sends both texts.
                 Current local sessions still guard dialogs, but through the app
                 or on old sessions this can answer whatever is open.

  Reply to an ordinary message with dure send NAME "answer". For a terminal
  question, read it with dure read NAME. Only if the user asks you to choose
  the highlighted answer, use dure send-keys NAME --ignore-draft Enter.
  The person answers Chat questions and approvals in the app. Only the person
  can trust a folder.
  A /command such as /compact goes without a header. Use a short command at
  an idle terminal prompt, without --from. Only Claude Code also takes one
  in Chat or during a turn. An inbox cannot run it. With --idempotency-key
  Dure skips the busy check, so the provider may drop the command.

  Dure adds [dure send · from AGENT] in an agent's Session or Chat shell,
  otherwise [dure send · unregistered]. Anyone can set a label, and
  a missing header does not prove that a person typed the text.
  Approvals for money, limits or credentials must come from the person in the app.

From a server to a computer that uses it
  --to-client AGENT  Put this first. Leave up to 16 KiB for that name or ID
                 from an agent on this backend. The person must allow messages.
  --parent       Use --to-client --parent to reach the agent that started you.
  --via P ID     Use --to-client --via P ID to relay to Agent ID on profile P.
  --client ID    Choose a computer by ID or 6+ initial characters. Otherwise
                 use the one that started you or the only one reading here.
  --wait-for-room DUR  Retry a full outbox about every 30s for e.g. 30m (max 2h).
                 Run in the background. Other errors or a lost reply stop it.
  --status ENTRY  Use --to-client --status ENTRY to check whether it waits,
                 arrived or failed. Delivery to the inbox doesn't prove a read.
  A plain send to an unmatched Agent ID or prefix can go to a client too.
  Use the answer command on a remote message.

For drafts and tracking, see dure skills get dure send
For replies between computers, see dure skills get dure servers
`;
