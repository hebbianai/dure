# Dure: person

## Tell the person something

`dure notify` reaches the person, never another agent. It goes through this
host's Dure backend, which keeps an agent's message for the person as a direct
message in their personal workspace, where they can read and answer it. Their
answer reaches you as a message after your turn; answer it with `dure notify`
again. The Dure app also shows it as a desktop notification titled with your
name and project (clicking it opens your conversation with them in Work, on
macOS), and the person's paired phone gets it too when its notifications are
set to All. Run outside an agent's pane, it is titled "Message from a command"
and is shown but not kept.

```sh
dure notify "Release v1.4 is published"
dure notify --json "I need your decision on the schema migration; the options are in my pane"
dure notify --file ./chart.png "The chart you asked for"
```

The conversation shows your message as Markdown, as Chat does: headings,
lists, tables, **bold**, `code` and links. Begin with a plain sentence
that says what you need because the notification shows the beginning as
written.

Give a command the person should run in a fenced code block of its own: the
exact text to paste, without `$`. Say why first. The block gets a copy
button. Short references stay inline. Pass several lines as one argument:

````sh
dure notify "$(cat <<'EOF'
The release job needs you: the GitHub CLI on the build Mac is signed out.
Paste this into Terminal, then answer here:

```sh
gh auth login --web
```
EOF
)"
````

`--file PATH` sends a file with your message, up to 10 of them, each a file
you can read of at most 32 MiB; the person opens it in your conversation. A file
the person sends you comes with their message as a path on this computer: open
it there.

When you send a file again because it changed, say which message it replaces:
the receipt of a message with files gives its number.

```sh
dure notify --replaces 41 --file ./plan.png -- "The legend is under the chart now"
```

The person sees the newest version, with the earlier ones folded under it, so
your words say what changed. Any version's number will do: the newest one is
replaced. It is quiet unless the person wrote after the version it replaces.
Only messages of yours with files are replaced, not a question or your final
response.

When work on the person's message takes more than a minute, first say what you
are doing with `dure notify --progress -- "Running the full check, about four
minutes"`. It changes one quiet line in the conversation, with no
notification. It is not your answer: that still has to reach the person. Any
other message by `dure notify` that was kept is your answer to them, and your
final response is then not sent, so put the whole answer in that message.

When the person has to choose, ask with the choices on a card, not as a
numbered list: give
`--option` 2 to 6 times (`--many` lets them pick more than one), or `--field`
1 to 4 times for short answers they fill in. Your message's words are the
question. Their answer comes to you as their message, in the words of what
they chose; they may answer in their own words instead. The receipt names the
question's message: once it needs no answer any more, withdraw it with
`dure notify --withdraw SEQ`. Never ask for a password, a key or a token in a
message or a field: a command that needs one gets it with `dure secret run`.

When their message says that your final response returns by itself, the
response can ask too: end it with one fenced code block marked `dure`, with a
line `question: TEXT` and 2 to 6 lines `- CHOICE` (`many: yes` lets them pick
more than one), or 1 to 4 lines `field: NAME = VALUE`. It becomes the same card.
A line `file: PATH` sends a file with the answer, up to 10. Dure reads it as the
answer comes in, only from your working folder or a temporary folder nobody else
can write to, and not through a link or a name that starts with a dot. The answer says which file
was not sent and why; send any other file with `dure notify --file`.
A block with anything else in it, or with text after it, stays in your answer as
you wrote it. A question that asks leave, or one with `--otherwise`, goes with
`dure notify`.

When you can go on without an answer, say with what: `--otherwise TEXT` with
`--by TIME` (`18:00`, or a date and time with its zone) or `--in DURATION`
(`30m`, `2h`, `1d`), within 7 days. The card shows the person both. If no
answer came by then, the question passes and Dure tells you: go on as you
said. The person may still answer it later; that comes as their message.

```sh
dure notify --option "Add the column now" --option "Wait for the backfill" "Which migration should I run?"
dure notify --field "Day=Monday" --field "Time" "When should the release go out?"
dure notify --option "Monday" --option "Tuesday" --otherwise "I'll take Monday" --in 2h "Which day for the release?"
```

The person can keep an answer as decided for the project, for every agent of
it. A question asked in a project with decisions you have not read is not
sent: `dure notify` exits 3 and prints them, with the command that sends your
question anyway. If one of them answers it, go on as decided and say so where
you would have asked ("As you decided on Dec 20: start fresh."); otherwise run
that command. A decision is never a permission: mark a question that asks leave
to spend money, delete, publish, give access or sign in with `--permission`,
which always goes out and is answered each time.

When a command needs a password, a key or a code, run it from your own shell
with `dure secret run NAME=LABEL -- <command...>`. If the person sent one first,
use its exact label. They may allow one release or repeated use in any command
until a time they chose. Otherwise the first run asks the person and exits 75.
Run the same command in the same folder when their answer comes. An answer is
for one release. The command gets the value in `NAME`, and what it
prints comes back with `[NAME]` in its place. The command runs as written,
without a shell: use a variable the program reads itself, such as `NPM_TOKEN` or
`PGPASSWORD`, or a script that reads `NAME`. Never put the value, or `"$NAME"`,
in its arguments. Your own shell expands `"$NAME"` first. Check the result before
retrying, since the command may run again. Older backends allow retries until
success. The default time limit is one hour. A take-back, agent removal or a
backend restart ends it sooner. Run it in your terminal pane or the shell a Chat agent runs
its commands in (macOS and Linux). Keep the command in the agent's process tree.

```sh
dure secret run NPM_TOKEN="npm token" -- npm publish
dure secret run PGPASSWORD="staging database password" -- psql -h db.internal -U app -c "select 1"
```

Notify when the person has to act or would want to know now: a decision only
they can make, a blocker you cannot clear, or the end of long work they are
waiting on. Do not notify:

- for progress, except the quiet line of `--progress`;
- for a finished turn, or an approval or input prompt: Dure already notifies
  those;
- to reach another agent: use `dure send` or the orchestration channel;
- twice for the same outcome, or to repeat a message that was rate limited.

An agent's message is 1 character to 16 KiB; the notification carries its
beginning. A command's is 1 to 280 characters. Line breaks are kept; other
control characters, invisible characters and characters that reorder text are
refused with exit 2. Each sender may send 3 at once, then 1 every 20 seconds,
and at most 30 an hour, and while 256 senders have each sent within the hour, a
new sender waits; past that the message is neither kept nor shown, and its
receipt carries `retryAfterMs`. A computer shows at most 6 at once, then 1 a
minute, and 100 a UTC day, for all its senders together. Of those, 1 at once
and 10 a day are kept for questions (`--option` or `--field`): a message that
asks nothing leaves them, so a question still notifies when reports have used
the rest. On a server, a question's phone part counts as any other message on
the person's computer, which passes its servers' messages on only while fewer
than 70 of its 100 for the day are used, its own included.
It passes on at most 35 messages per UTC day from each server. That server's
agents and commands share the first 25. Only its agents can use the last 10. Never turn a
report into a question to get past a limit. Past any of these limits, your message is still kept. A burst over the pace
limit stays quiet. After
the daily limit, Dure sends a count of new messages in Work at most once
every 10 minutes. The receipt's `summary` gives the count, time (`atMs` in
Unix milliseconds) and whether the summary is still `pending`. The receipt's
`computerLimit` names the limit (`pace` or `day`), the `most` of it a message
like yours may use, `forQuestions` when the rest is kept for questions, and
`againInMs` until individual notifications resume. Do not send it again. Your first 3
messages after the person wrote to you answer them, and the limits of the
computer that runs you do not hold back their notifications; on a server, the
phone part still counts against the person's computer's limits. A message from a muted agent, or while
notifications are off, is kept without one too: do not retry or route around a
mute. The command exits 0 when the message was kept
or shown, and 1 when neither. It says in words what the desktop and the phone
part came to, and why. `--json` prints the receipt: `status`
(`delivered`, `kept` for kept with no notification known of, `not_delivered` or
`rate_limited`), `alerted`, `kept` (where the message is kept, or `null` with
the reason in `notKept`), `agent`, `desktop.status` and `phone.status`. A message
with status `kept` is in your conversation with the person even when no app or
phone could be notified: say that it was kept, and do not send it again. Desktop
`unconfirmed` means the app was told and has not said whether it showed the
message, which it may have: do not send it again. A
`queued` phone part means this computer took it for the phone; past the
phone's own limits (about 100 a day, 10 at once from one computer) it arrives
late or not at all. When a Dure app was told of an agent's message, a phone
paired with this computer gets it 10 seconds later, and not at all when the
person reads it in the app first.

The sender is self-declared. As with `dure send`, any process of the same OS
user can claim a pane's Session, so a notification does not prove who sent it.
On a server or SSH host, that host's Dure backend keeps an agent's message
even when no app is connected. A message is shown while the Dure app on the
person's computer runs an agent through that backend, and it reaches their
iPhones through that computer, a command's message included. The receipt there
speaks only for phones paired with that host, and says so: with none, its
phone part is `not_sent` with reason `no_phone`, which is not a failure to
reach the person's phone. A phone paired with that host as well gets a
command's message from the host alone when the host answers their computer in
time, as "A command sent you a message."

## Post in the person's channels

The person can keep channels in their personal workspace, on the backend that
runs you, and add you to them. Post there what they asked to read there:

```sh
dure channel list
dure channel post notes "The tests pass; the report is in my pane"
dure channel post notes --reply-to 12 "Fixed in the pull request"
```

Run in your own shell or terminal, it speaks as you, the agent: only an agent
the person added comes in, and one that wasn't is told so. `list` shows the
channels you read. A message is at most 16 KiB, and what looks like a secret is
taken out before it is posted. Text that could be read as an option goes
after a lone `--`. A post sent again from the same shell with the same
`--request-id KEY` is posted once; one whose answer didn't come back says its
key, to send it again with. A post says
which agents it names a limit kept it from. It exits 0 when it posted and 2
when it was refused or failed. If the workspace is off or you weren't added,
that is the person's to change: say so instead of retrying.
