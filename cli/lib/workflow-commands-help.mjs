// The `dure workflow` commands, in the command-help.mjs shape (#2100).

/** The `dure workflow` subcommands. */
export const WORKFLOW_COMMANDS = Object.freeze({
  command: "dure workflow",
  title: "dure workflow — delegated workflow control",
  rows: [
    {
      name: "delegate",
      usage: [
        "dure workflow delegate --summary <text> (--file PATH | --stdin | --instructions <text>)",
        "                       [--provider ID] [--idempotency-key KEY] [--json]",
      ],
      summary: ["Hand a task to a new worker; wait for its result with dure wait --task"],
    },
    {
      name: "done",
      usage: ["dure workflow done --task <id> --dispatch <id> --generation <n> [--result <text>] [--json]"],
      summary: ["Complete work as the current exact Hmux worker session"],
    },
    {
      name: "show",
      usage: ["dure workflow show --task <id> --dispatch <id> --generation <n> [--backend ID] [--json]"],
      summary: ["Read an existing delegated-work receipt"],
    },
  ],
  notes: [
    {
      about: ["delegate"],
      text: `delegate starts one new worker for the Agent this command runs in, the same as the
app's Delegate task action. Run it from a managed local Agent Session the app lists.
The worker starts in that Agent's workspace with its permission mode, receives the
summary and up to 16 KiB of instructions, and finishes with 'dure workflow done'.
--provider defaults to the calling Agent's provider. delegate prints the task,
dispatch and generation for 'dure wait --task' and 'show'. Both report what
became of a held first prompt. If it was lost, the wait ends and says how to
send it again. After an uncertain
outcome, rerun the same command with the printed --idempotency-key; a new key
starts another worker.`,
    },
    {
      about: ["done"],
      text: `done resolves the exact generation of the current managed Hmux worker Session and completes it.
--result records up to 16 KiB of result text in the same canonical receipt.`,
    },
    {
      about: ["show"],
      text: "show reads existing receipts without inferring Hmux Session state.",
    },
    {
      about: ["done", "show"],
      text: "done and show accept no Session or provider identities as flags.",
    },
  ],
});
