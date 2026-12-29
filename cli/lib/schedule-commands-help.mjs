// The `dure schedule` commands, in the command-help.mjs shape (#2100).

/** The `dure schedule` subcommands. */
export const SCHEDULE_COMMANDS = Object.freeze({
  command: "dure schedule",
  title: "dure schedule   Run tasks on a schedule",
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
      name: "prune",
      usage: ["dure schedule prune <id> [--yes] [--backend ID] [--json]"],
      summary: ["Preview or remove idle agents from a schedule"],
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
      text: `All commands take --backend ID and --json. The local or SSH backend must
run. After an uncertain change, repeat it with the printed --idempotency-key.
Examples and cleanup   dure skills get dure schedules`,
    },
    {
      about: ["create", "put"],
      text: `Each run starts a new agent in its own Git worktree unless you choose otherwise.
Defaults are UTC and claude. The app can stay closed for Chat.
Terminal runs and folder trust need it on the host.
--no-worktree shares the project root, including non-Git folders.
--agent NAME|ID gives an existing agent its own turn. It waits during work,
questions, approvals, limits or sign-in. Later prompts merge into it.
Changing the prompt or target, disabling or deleting drops a waiting prompt.
Ending or removing the agent disables the schedule.
While the person decides folder trust, runs due are skipped. “Don't trust”
pauses the schedule. “Don't ask” never grants trust.
Put options before --, even after prompt text. Quote flags in the prompt
or start a literal prompt with --.`,
    },
    {
      about: ["set"],
      text: `Read N from show. Set keeps history and changes only the fields given.
--disabled pauses future runs. --enabled resumes them.`,
    },
    {
      about: ["prune"],
      text: `Prune previews stuck runs and finished Chat runs. It skips agents working,
written to since launch, managing others, started by hand or holding unsaved work.
Check terminal warnings. --yes checks again and removes only unused agents,
keeping workspaces. Exit 0 means no removal failed.
Disable the schedule first to prevent new runs. Older backends with runtime
observation handle only stuck runs, without these protections.`,
    },
    {
      about: ["runs", "inspect"],
      text: `Started confirms launch only. Missing runtime status doesn't prove exit.
Trust the retained completion report.`,
    },
  ],
});
