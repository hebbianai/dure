// The `dure skills` commands, which read the guides this CLI ships and
// install them as agent skills, in the command-help.mjs shape.

/** The `dure skills` subcommands. */
export const SKILLS_COMMANDS = Object.freeze({
  command: "dure skills",
  title: "dure skills — read the guides bundled with this CLI and install them as agent skills",
  rows: [
    {
      name: "get",
      usage: ["dure skills get <name> [topic] [--json]"],
      summary: ["Read the guide bundled with this CLI, or one topic of it; no running app required"],
    },
    {
      name: "list",
      usage: ["dure skills list"],
      summary: ["List the bundled skills"],
    },
    {
      name: "path",
      usage: ["dure skills path"],
      summary: ["Print the folder that holds the bundled skills"],
    },
    {
      name: "status",
      usage: ["dure skills status [--json]"],
      summary: ["Show every bundled skill's install state per provider in your home folder"],
    },
    {
      name: "install",
      usage: ["dure skills install [name] [--global] [--provider claude|codex|all]"],
      summary: [
        "Install a bundled skill into this folder's .claude/skills",
        "--global installs into ~/.claude and ~/.codex instead; without a name, every bundled skill",
      ],
    },
    {
      name: "update",
      usage: ["dure skills update <name|--all> --global [--provider claude|codex|all]"],
      summary: [
        "Re-install outdated, modified and unmanaged skills in your home folder; leaves current ones alone",
        "--global is required: receipts are per user, not per project",
      ],
    },
    {
      name: "refresh",
      usage: ["dure skills refresh --global"],
      summary: ["Update only the skills an older Dure installed and nobody changed, as the app does after an update"],
    },
    {
      name: "remove",
      usage: ["dure skills remove <name> [--provider claude|codex|all]"],
      summary: ["Remove an installed skill and its receipt from your home folder"],
    },
  ],
  notes: [
    {
      about: ["get"],
      text: `get prints the guide of the CLI you run, also when an installed copy is older.
A guide names its topics; with one, get prints that page instead, and an unknown
topic is answered with the ones there are. --json adds that CLI's version and build.`,
    },
    {
      about: ["status", "update"],
      text: `Each bundled skill has one of these states for each provider. A provider without a
folder (~/.claude, ~/.codex) is skipped.
  current     the installed file is the one this CLI ships, or a newer Dure installed it
  outdated    this CLI ships another version than the one installed
  modified    the installed file was changed after Dure installed it
  unmanaged   the file is there, but Dure has no receipt for it
  missing     not installed`,
    },
    {
      about: ["list", "status"],
      text: `dure-orchestration is shipped separately: status shows only whether it is there,
and dure integration install installs it.`,
    },
    {
      about: ["install"],
      text: `Without --global, install copies one skill (dure unless you name another) into the
folder it runs in, writes no receipt and ignores --provider.`,
    },
    {
      about: ["install"],
      text: `With --global, a skill that a newer Dure installed stays; remove it first to install
this CLI's. A provider without a folder (~/.claude, ~/.codex) is skipped, unless
--provider names it: then install creates the folder. --all is the same as no name.`,
    },
    {
      about: ["update"],
      text: `update overwrites a modified or unmanaged file with the one this CLI ships.
It doesn't install a skill for the first time; use install for that.`,
    },
    {
      about: ["remove"],
      text: `remove deletes the installed file, edited or not, for every provider unless
--provider names one. It also removes a skill that this CLI no longer ships, and
leaves the ones in a project's .claude/skills alone.`,
    },
  ],
});
