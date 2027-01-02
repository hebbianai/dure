# Dure: owe

## Track dated commitments

When you promise a person or another agent a deliverable by a time, record it
with `dure owe` instead of keeping it only in your conversation or a local file.
Commitments live in the Dure backend keyed by durable agent identity, so they
survive context compaction, restarts, handovers, provider moves, and account
switches.

```sh
dure owe add --to person --due 09:00 "Report nightly test status"
dure owe add --to lead --due "Jan 3 12:00" "Decision on schema migration"
dure owe add --to reviewer --in 2h "Send updated benchmark numbers"
dure owe list                                   # open commitments involving you
dure owe list --all                             # all open commitments on the backend
dure owe move owe-0123456789 --due "tomorrow 10:00" "Waiting on CI"
dure owe done owe-0123456789 "Published in #5709"
dure owe cancel owe-0123456789 "Superseded by another task"
dure owe show owe-0123456789
```

- **Wakes when due:** When an open commitment owned by an agent reaches its due
  time, Dure delivers a wake message to that agent (including waking a resting
  agent). Rescheduling with `dure owe move` arms a new wake for the new time.
- **Survives compaction and switches:** Open commitments stay in the backend
  store across compactions, restarts, handovers, provider moves, and account
  switches. Read them anytime with `dure owe list`; Dure also reminds active
  turns after a compaction and appends a compact summary to restart, restore,
  account-switch, and provider-move notices when one is sent.
- **Visible to both sides:** Inside an agent session, `dure owe` / `dure owe list`
  shows open commitments owed by you and owed to you, ordered by due time.
  Counterparts named by agent name, `project/name`, or Agent ID are linked by
  their durable Agent ID so renaming or restarting them keeps visibility intact.
- **Local writes & limits:** Recording and updating commitments (`add`, `move`,
  `done`, `cancel`) run locally on macOS and Linux backends (up to 256 open
  commitments per owning agent); reading (`list`, `show`) also works over SSH.
