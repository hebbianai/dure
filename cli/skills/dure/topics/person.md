# Dure: person

`dure notify --help` has every option and what each receipt means.
`dure secret run --help` and `dure channel --help` do the same for theirs.

## Tell the person something

```sh
dure notify "Release v1.4 is published"
dure notify --file ./chart.png "The chart you asked for"
dure notify --progress -- "Running the full check, about four minutes"
```

Your message is kept in your conversation with the person in Work, on the
computer and the phone, and they are notified unless the receipt says why
not. Their answer comes to you as a message after your turn. Begin with a plain sentence that says what you need:
the notification shows the beginning. The conversation shows Markdown. A
command they should run goes in a fenced code block of its own, as the exact
text to paste, with the reason before it.

Write when the person has to act or would want to know now, once for each
outcome: a decision only they can make, a blocker you cannot clear, the end
of long work they wait for. Progress goes in the one quiet line of `--progress`, which is not your
answer. Once any other message of yours was kept, your final response is not
sent, so that message carries the whole answer. A finished turn and an
approval prompt need nothing: Dure notifies those.

When you send a file again because it changed, `--replaces SEQ` folds the
older version under the new one; the receipt of a message with files gives
its number. A file the person sends you comes as a path on this computer.

## Ask

```sh
dure notify --option "Add the column now" --option "Wait for the backfill" "Which migration should I run?"
dure notify --field "Day=Monday" --field "Time" "When should the release go out?"
dure notify --option "Monday" --option "Tuesday" --otherwise "I'll take Monday" --in 2h "Which day for the release?"
```

Choices go on a card, not in a numbered list; `--many` lets the person pick
more than one. Their answer comes as their message, in the words of what they
chose or in their own. `--otherwise` with `--in` or `--by` says what you go
on with when no answer comes, and Dure tells you when that time has passed.
The receipt prints the command that withdraws a question once it needs no
answer.

- **Exit 3, with decisions printed:** the person decided something for this
  project that you haven't read. If one of them answers your question, go on
  as decided and say so where you would have asked ("As you decided on Dec
  20: start fresh."). Otherwise run the command it printed, which sends the
  question.
- **Leave to spend money, delete, publish, give access or sign in** is asked
  with `--permission`, each time: a decision is never a permission.
- **Never ask for a password, a key or a token** in a message or a field: a
  command that needs one gets it with `dure secret run`.

When their message says that your final response returns by itself, the
response can ask too. End it with one fenced code block marked `dure` and
nothing after it: a line `question: TEXT` with 2 to 6 lines `- CHOICE`
(`many: yes` for more than one) or 1 to 4 lines `field: NAME = VALUE`, and a
line `file: PATH` for each file in your working folder, up to 10. The answer
says which file was not sent and why. A block that holds anything else stays
in your answer as text and asks nothing. A question that asks leave, or one
with `--otherwise`, goes with `dure notify`.

## A password, a key or a code

```sh
dure secret run NPM_TOKEN="npm token" -- npm publish
dure secret run PGPASSWORD="staging database password" -- psql -h db.internal -U app -c "select 1"
```

The person gives the value in the app, and only the command gets it, in the
variable you named. The first run asks them and ends at once with exit 75:
run the same command in the same folder when their answer comes. Never write
the value, or `"$NAME"`, in the command's arguments: your own shell expands
it first. Use a variable the program reads itself, or a script that reads
it. Check the result before you run it again, since the command may run
twice. It isn't available on Windows yet.

## When nobody was notified

The receipt says what the desktop and the phone came to, and why. A message
that was kept is in your conversation for the person to read, also when no
app or phone could be notified: say that it was kept, and don't send it
again. A message that was rate limited and not kept is sent once more after
the time the receipt gives. A mute, notifications that are off and this
computer's limits are the person's: don't go around them, and never turn a
report into a question to get past a limit.

## Channels

```sh
dure channel list
dure channel post notes "The tests pass; the report is in my pane"
dure channel post notes --reply-to 12 "Fixed in the pull request"
```

Post in a channel what the person asked to read there. Only an agent they
added comes in. If the workspace is off or you weren't added, that is theirs
to change: say so instead of trying again.

## Notification limits

The first 3 replies after the person writes bypass this computer's limits.
Phone alerts relayed from a server still count on the person's computer.

- Each sender has 3 at once, then 1 every 20 seconds, at most 30 an hour.
  With 256 senders active in the last hour, a new one waits.
- A computer allows 6 at once, then 1 a minute, 100 per UTC day. It reserves
  1 at once and 10 a day for questions.
- It relays server alerts, including questions, only below 70 used that day
  including its own. Each server gets 35 per UTC day. Agents and commands
  share the first 25. Only agents can use the last 10.
- A phone takes about 100 a day, 10 at once per computer, then 1 a minute.
  If paired to both, it gets a command alert only from the server when the
  server answers in time. It reads “A command sent you a message.”

Settings > Notifications > Messages from agents controls desktop and phone
alerts.
