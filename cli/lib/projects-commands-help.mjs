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
      name: "reader",
      usage: ["dure projects reader PROJECT [AGENT | --off] [--backend ID] [--json]"],
      summary: ["Show, choose or turn off the agent that reads finished pull requests"],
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
    {
      name: "redact",
      usage: [
        "dure projects redact show <project> [--backend ID] [--json]",
        "dure projects redact add-pattern <project> <name> (--literal TEXT | --wildcard GLOB)",
        "                       [--case-sensitive | --ignore-case] [--replacement TEXT]",
        "dure projects redact remove <project> <name> | clear <project>",
      ],
      summary: ["Inspect or configure a project's redaction patterns"],
    },
  ],
  notes: [
    {
      about: ["reader"],
      text: `Automatic reviews are off by default. For open pull requests out of draft, Dure
asks one at a time after checks pass. If no checks appear, Dure looks again at
least five minutes later before asking. Show the reader to see its current question,
how many wait and whether it can answer. The base branch's CODEOWNERS names the files to read.
A blanket * counts only without narrower rules. Without CODEOWNERS all files count.
A reader you choose instead gets the questions that wait for the earlier one.
An agent using your GitHub login can merge outside Dure.`,
    },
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
program that runs as your own user and changes Dure's files. While a project's
record can't be read, its agents also don't retry after a provider's passing error.
Not covered: an agent that sends text to an agent of another project.`,
    },
    {
      about: ["redact"],
      text: `Configure per-project redaction patterns layered on top of Dure's built-in
rules (home paths, personal emails, registered logins, private hosts/IPs, and
known keys or tokens). Profiles are stored per project on the selected backend
and enforced by cloud task checks, dure redact, and --redact on dure read,
dure transcript, and dure runs show.

Patterns are stored readable and are not for passwords or secrets (add-pattern
refuses text that Dure's built-in rules recognize as a key or token).

  --literal TEXT      Exact substring match (case-sensitive by default; >= 3 chars).
  --wildcard GLOB     Bounded token/path glob with * and ? (case-insensitive by
                      default; >= 3 literal chars, no whitespace), e.g.
                      "*.corp.internal", "https://*.corp.example", "acct-*",
                      "*/secret-project", or "/srv/tenants/*".
  --case-sensitive    Force case-sensitive matching.
  --ignore-case       Force case-insensitive matching.
  --replacement TEXT  Custom placeholder (default: [redacted:<name>]).

An agent may add a pattern under a new name with the default marker (show
records who added each rule). Setting a custom replacement, replacing an
existing pattern, removing a rule, or clearing the profile requires a person.
This keeps an agent from removing a rule by mistake. It doesn't protect against
a program that runs under your own account.`,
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
