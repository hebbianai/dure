# Dure: reserve

## Reserve named shared resources with time windows

Use `dure reserve` when several agents coordinate exclusive time windows on a
named resource (such as a shared host, a staging database, or an exclusive test
slot) or must stay out of recurring UTC blackout windows.

```sh
# Ask "may I act on staging-db now for 15 minutes?" and reserve if clear:
dure reserve staging-db --for 15m --note "running migration checks"
dure reserve staging-db --for 15m --check       # check only, record nothing
dure reserve shared-mac --from 2027-01-02T16:00:00Z --for 30m
dure reservations                               # active windows, blackouts, precedence
dure reservations staging-db --json
dure reserve release staging-db                 # end your own active reservation early
```

Exit status is `0` when the window is free (and reserved unless `--check` was
passed), `3` when blocked by another holder or a standing UTC blackout (naming
the current holder, blocking window, and next available time), and `2` on
invalid usage, permission refusal, or backend error.

Reservations expire automatically at the end of their window. Renewing your own
overlapping window replaces it in place. Back-to-back windows (`[10:00, 10:15)`
and `[10:15, 10:30)`) do not conflict. Creating or releasing reservations runs
locally on macOS and Linux backend hosts where OS peer identity is verified;
`dure reservations --backend ID` and `dure reserve ... --check --backend ID`
inspect availability over SSH.

## Precedence and standing blackouts (owner-configured)

Only the local owner (outside an agent session, on the backend host itself) can
add or remove standing UTC blackout windows and holder precedence rules, or
release another holder's reservation (with `--holder NAME`, `--all`, or the
reservation ID):

```sh
dure reserve blackout add billing-svc 14:20-15:04 --label "daily quiet window"
dure reserve blackout add deploy-prod 23:00-02:00 --days mon-fri --override-precedence 100
dure reserve blackout remove BLK_ID
dure reserve precedence set AGENT_ID 100 --resource staging-db
dure reserve precedence remove AGENT_ID --resource staging-db
```

By default every holder has precedence `0`, and first holder wins among equal
precedence. For a Dure agent, pass its immutable Agent ID (from
`dure runs show NAME` or `dure ls --json`) rather than its mutable display name.
A holder whose owner-set precedence is strictly higher preempts overlapping
lower-precedence reservations (use `--no-preempt` to wait instead). Preemption
does not notify or stop the previous holder automatically, so they may still be
working on the resource: tell the agent named in the `Preempted` output with
`dure send`, and re-check with `dure reserve <RESOURCE> --for <DURATION> --check`
before starting another longer step. Hard blackouts (without
`--override-precedence`) block every holder regardless of precedence. An agent
cannot raise its own precedence, change blackouts, or release another holder's
reservation.
