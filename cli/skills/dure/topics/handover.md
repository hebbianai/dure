# Dure: handover

## One session, one job

As far as possible, a session does one job. When a new job comes that has
nothing to do with yours, don't take it on: give it to another agent, or start
one with `dure run`. A small question, or a step your own job needs, is not a
new job. When your job is done, say so, so that you can be ended.

### When you have too much to do

Give away a part that can go on independently when that would help and the
person and project allow it. Count what will still come in for that part, not
only what is open now. Otherwise keep going. Dure tells you once when you got
more than 45 messages in 3 hours; for Claude and Codex in a terminal, what the
person types there counts too. For example:

```sh
dure run --hand-off "Review the tests in crates/x for #4890 and tell me what fails"
```

The hand-over line quotes the first sentence, up to the first line break.
Put details and limits below it. Leave out secrets. Add `--issue 4890` to reuse an idle worker
who reports to you and holds that claim. Add `--reporter NAME` for each
agent reporting on that part. To move workers too, add `--with CHILD...`
after the brief (up to 32). Their results and open questions follow the
new agent once it takes the work. Repeat the command after a lost reply.

A person's approvals stay with them. Check an uncertain delivery before acting
again, especially for a payment, an order or a deploy.

### When compaction takes too long

If the conversation itself takes too long to compact, use one of these
commands with a local Claude agent's ID or name, in Chat or a terminal.

- `dure runs handover AGENT --json` asks it for a handover and starts a fresh
  conversation from its answer. The same agent continues in the same folder
  with the same account and model. The old conversation stays in History.
- `dure runs compact AGENT --json` keeps the goal, decisions, open tasks and
  changed files. The agent loses the other details.

The command is consent. Both wait for the current turn to end. If you ask
for yourself, finish your turn so the request can start.
Input sent straight to the terminal by a person, `dure send` or a phone goes
to the old conversation, and if it mixes with the handover turn, Dure stops
the handover and leaves that conversation unchanged.

If the command reports `uncertain`, the new conversation started but the
handover may not have arrived. Check the conversation before choosing
**Send it again** in Dure. The × discards the saved copy.

Messages sent from Dure meanwhile wait and follow in their order, also when
the agent's terminal is replaced. `dure runs show AGENT` says how many wait. A
message that may not have arrived, or that was for another conversation, is
never sent again by itself: the person reads it above the message box and
chooses.
