// The `dure schedule` commands, in the command-help.mjs shape (#2100).

/** The `dure schedule` subcommands. */
export const SCHEDULE_COMMANDS = Object.freeze({
  command: "dure schedule",
  title: "dure schedule — detached automation runs",
  rows: [
    {
      name: "create",
      usage: [
        "dure schedule create [--id ID] [--name NAME] [--project PROJECT | --path PATH]",
        "                     [--provider ID] --cron \"M H D M W\" [--timezone IANA]",
        "                     [--model MODEL] [--effort EFFORT]",
        "                     [--no-worktree | --base-commit SHA] [--credential-reference ID --credential-generation GENERATION]",
        "                     [--expected-revision N] [--disabled] [--idempotency-key KEY] <prompt>",
        "dure schedule create --agent AGENT [--id ID] [--name NAME] --cron \"M H D M W\" [--timezone IANA]",
        "                     [--expected-revision N] [--disabled] [--idempotency-key KEY] <prompt>",
      ],
      summary: [
        "Run durable schedules on the selected backend",
        "Project path defaults to cwd; same contract for local and SSH",
        "--agent sends the prompt to an agent that exists instead of starting one",
      ],
    },
    {
      name: "put",
      unlisted: true,
      usage: [
        "dure schedule put [--id ID] [--name NAME] [--project PROJECT | --path PATH]",
        "                  [--provider ID] --cron \"M H D M W\" [--timezone IANA] <prompt>",
      ],
      summary: ["Alias for dure schedule create"],
    },
    {
      name: "list",
      usage: ["dure schedule list [--backend ID] [--json]"],
      summary: ["List schedules on the selected backend"],
    },
    {
      name: "show",
      usage: ["dure schedule show <id> [--backend ID] [--json]"],
      summary: ["Show one schedule and its current revision"],
    },
    {
      name: "set",
      usage: [
        "dure schedule set <id> --expected-revision N [--enabled | --disabled] [--cron \"M H D M W\"]",
        "                  [--timezone IANA] [--name NAME] [--prompt TEXT] [--model MODEL]",
        "                  [--effort EFFORT] [--idempotency-key KEY]",
      ],
      summary: ["Pause, resume or edit fields of a schedule with a revision check"],
    },
    {
      name: "delete",
      usage: ["dure schedule delete <id> --expected-revision N [--idempotency-key KEY]"],
      summary: ["Delete a schedule with a revision check"],
    },
    {
      name: "run-once",
      usage: ["dure schedule run-once <id> --expected-revision N [--idempotency-key KEY]"],
      summary: ["Queue one test run without changing the schedule"],
    },
    {
      name: "runs",
      usage: ["dure schedule runs [id] [--backend ID] [--json]"],
      summary: ["List scheduled run history and live provider attention"],
    },
    {
      name: "inspect",
      usage: ["dure schedule inspect <run-key> [--backend ID] [--json]"],
      summary: ["Read the retained report of one scheduled run"],
    },
    {
      name: "clean",
      usage: ["dure schedule clean <id> [--yes] [--backend ID] [--json]"],
      summary: ["Preview unused agents from stuck or finished timed runs. Add --yes to remove them."],
    },
    {
      name: "prune",
      usage: ["dure schedule prune <id> [--yes] [--backend ID] [--json]"],
      summary: ["List or remove idle, stalled Runs of a schedule"],
    },
  ],
  notes: [
    {
      about: ["list", "show", "set", "runs", "inspect"],
      text: `A schedule that starts agents pauses itself after three timed runs in a row without progress.
After 10 minutes, a run counts if it failed to start, reported no turn, or is waiting for
folder trust or an answer before its first turn, and a sign-in or usage limit still counts
even after a turn. If the provider doesn't report turns to Dure, a terminal run counts
only if it fails to start or waits for folder trust.
If you trust the folder after the pause, the waiting run starts, but the schedule stays off
until you run dure schedule set ID --enabled --expected-revision N with the revision from show.`,
    },
    {
      text: `All commands support --backend ID and --json. Runs use an isolated Git worktree by default.
The local or SSH control plane must be running; the IDE can be closed.`,
    },
    {
      about: ["create", "put"],
      text: `Options may follow the prompt before --. After --, a separate own option
following prompt text is refused; put options before -- or quote them inside the prompt.
Unknown flags are refused before -- unless quoted inside the prompt.
A scheduled agent hibernates after 30 minutes of confirmed idle. Once it has stopped, its
worktree is removed only if it is clean and every commit is on the default branch.
Runs start on the provider's chat runtime when the host has one, like a new agent in the app;
read them with dure runs show. Otherwise they are terminal runs, which need the Dure app there.
Hibernation and worktree removal apply on both runtimes; a chat run's idle time is its conversation's.
A schedule saved in the app with “New agents open in” set to Terminal starts terminal runs.
--no-worktree runs in the registered project root, including non-Git directories.
It requires backend capability schedule.worktree_project_root_v1; shared files are not isolated.
--agent takes an agent's ID or name and none of the options that describe a new agent. Its prompt
takes a turn of its own: while the agent works, has a question or an approval open, or its last turn
stopped at a usage limit or its sign-in it waits, and a later one of the schedule is merged into it.
One that still waits when its schedule is turned off or deleted, or comes to send another prompt or to
another agent, is not sent. Once the agent was ended or removed, the schedule turns itself off. It requires backend capability schedule.agent_target_v1.
A run whose provider doesn't trust its folder waits for the person's answer in Dure while the app
is open on the backend's computer; runs of its schedule that come due meanwhile are skipped. Only
the person can answer, and Don't trust pauses the schedule. Without the app, a Claude run fails with schedule_claude_project_trust_required:
run it again while the app is open, and Dure asks. Choosing “Don't ask” does not grant folder trust.`,
    },
    {
      about: ["set"],
      text: `Set changes only the given fields in place and keeps the schedule's revision history:
--disabled pauses future runs, --enabled resumes them. Read N from show.
Project, provider, permissions, credentials and workspace policy are kept as recorded.`,
    },
    {
      about: ["run-once", "inspect"],
      text: "Run-once queues a test without changing the schedule. Inspect reads the retained report.",
    },
    {
      about: ["prune"],
      text: `Prune lists the schedule's idle Runs: started, no report, and no turn running, such as a
Run stuck at a provider prompt or limit. --yes removes each one as dure remove does, keeping its
workspace; working, sleeping and unobserved Runs are left alone. Disable the schedule first
if it should launch no more. Prune needs backend capability schedule.runtime_observation_v1.`,
    },
    {
      about: ["runs", "inspect"],
      text: `Runs/inspect show live provider attention when supported. Started means launch accepted, not task completed.
Unavailable runtime status does not prove exit. A retained completion report remains authoritative.`,
    },
  ],
});
