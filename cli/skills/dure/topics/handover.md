# Dure: handover

## One session, one job

As far as possible, a session does one job. When a new job comes that has
nothing to do with yours, don't take it on: give it to another agent, or start
one with `dure run`. A small question, or a step your own job needs, is not a
new job. When your job is done, say so, so that you can be ended.

### When you have too much to do

An agent that already has too much should split it. Any agent can get there,
not only one that leads others: you compact your conversation often, messages
come faster than you finish them, or you run nearly every command yourself.
Don't wait to be told; when you see it, decide yourself whether part of your
work can go to another agent:

- **Several kinds of work:** give one kind away, with the agents that report to
  you about it. Choose one whole kind, not a random half.
- **One large task:** give away a part that can go on without you, with its own
  files and checks, and keep putting the results together yourself. If no part
  can go on alone, carry on.
- **The person or the project's instructions say not to hand work over:** then
  don't.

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

### How to hand work over

Hand over one part at a time, and see whether it helped before you hand over
another:

1. **Check who owns the work.** If another agent already owns it, stop here.
   Don't send it again. Otherwise write a brief to a file with the state of
   the work, what is open, where it is (branch, worktree, issue), whom to
   report to, and the limits and safety rules that apply. Put no secrets in
   it, and keep the file out of what gets committed. Ask the new agent to
   answer once it has read the brief and looked at the current state itself.
2. **Pass on nothing you can't give.** The new agent has no permission you
   don't have. An approval a person gave you is not passed on, and the new
   agent asks again, unless the person said that the approval may go with the
   work: then quote their words in the brief. Decisions that belong to the
   person stay with the person.
3. **Choose one agent.** Check `dure ls` first.
   - No idle agent and a free slot? Start one with `dure run --prompt-file brief.md`.
     Check that `parentAgent` or `parent` in `dure runs list --json` links the
     Run to you. If the start is uncertain, find its record before retrying.
   - Use `dure send AGENT --file brief.md` only for an agent you found idle in
     `dure ls`. Prefer one familiar with the work. Never guess a recipient.
   - With no capacity, start nobody. Account, usage and load limits still apply.
4. **Wait for its answer.** Until the new agent says it has read the brief and
   looked at the current state itself, the work is still yours. This matters
   most for what must never run twice or be dropped: a deploy, a payment, an
   order.
5. **Then stop doing that work.** Don't do it in parallel.
6. **Then tell each agent that reports to you about that work** whom to write
   to from now on: `dure send REPORTER "From now on, send your reports on
   <work> to <agent>."` Forward what still arrives about it to the new agent.
7. **Say what you did, in one line of your answer:** `Handed <work> to
   <agent>.` Tell the agent that manages you the same with `dure send`.
   Count only agents the person can reach in Work. A task inside your own
   session does not count as a separate worker.

If a limit stops the start, or no agent can take the work, tell the agent that
manages you, or the person with `dure notify` if nobody manages you, and carry
on.
