// The `dure projects` commands, in the command-help.mjs shape (#2100).
import { DURE_SLUG_RULE } from "./contracts/protocol-identity.mjs";

/** The `dure projects` subcommands. */
export const PROJECTS_COMMANDS = Object.freeze({
  command: "dure projects",
  title: "dure projects — inspect and register directories in a backend's project catalog",
  rows: [
    {
      name: "list",
      usage: ["dure projects list [--backend ID] [--json] [--verbose] [--deadline-ms N]"],
      summary: ["List backend project identities without the app daemon"],
    },
    {
      name: "show",
      usage: ["dure projects show <id> [--backend ID] [--json] [--verbose] [--deadline-ms N]"],
      summary: ["Read the exact project authority used by daemonless spawn"],
    },
    {
      name: "register",
      usage: [
        "dure projects register <id> [--path PATH] [--name NAME]",
        "                       [--backend ID] [--json] [--verbose] [--deadline-ms N]",
      ],
      summary: ["Register cwd or the specified path on the selected backend"],
    },
    {
      name: "accounts",
      usage: ["dure projects accounts <id> [--backend ID] [--json] [--verbose] [--deadline-ms N]"],
      summary: ["Show which accounts this project's agents may use"],
    },
  ],
  notes: [
    {
      about: ["register"],
      text: `Register a directory explicitly in the selected backend's project catalog.
Registration creates no Run, pane or worktree. It is separate from client project add.
<project-id> is a stable ID:
${DURE_SLUG_RULE}.

  --path PATH       Directory to register; defaults to the current directory.
                    Local paths are resolved from the current directory.
                    For SSH, use an absolute path on the selected backend.
  --name NAME       Display name; defaults to <project-id>.`,
    },
    {
      about: ["accounts"],
      text: `Show the allowed account set for a project on the selected backend (read-only).
When a project has an allowed account set, only those accounts may be used for
its agents (replacing recovery groups and same-organization rules), and every
registered account in the set counts as on the recovery list for that project;
cross-provider moves still require the person's switch for that provider.
An empty set allows no accounts.
Only the person in the Dure app can widen a project's account set: the CLI
never widens a set and never moves or starts an agent outside its set
(--anyway included).
Known limit: this keeps agents to the rule. It doesn't protect against a
program that runs as your own user and changes Dure's files.
Not covered: an agent that sends text to an agent of another project.`,
    },
    {
      text: `  --backend ID      Select the backend (otherwise DURE_BACKEND_PROFILE or default).
  --json            Print a structured result. source.backend carries the backend
                    identity, protocol and capabilityCount.
  --verbose         Also include the backend's full capabilities list in source.backend.
  --deadline-ms N   Request deadline, 1-10000 ms (default 2500).
  --help, -h        Print this help without contacting a backend.

dure run --path PATH selects the registered project containing that directory.
Without --project or --path, Run uses the current directory as its selector.
Keep the same backend selection when registering and running a project.`,
    },
  ],
});
