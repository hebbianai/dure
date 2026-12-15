// The `dure spaces` commands, which read this computer's Spaces and their
// panes' sessions without the app, in the command-help.mjs shape.

/** The `dure spaces` subcommands. */
export const SPACES_COMMANDS = Object.freeze({
  command: "dure spaces",
  title: "dure spaces — read client-local Spaces and their panes' sessions without the app",
  rows: [
    {
      name: "list",
      usage: ["dure spaces list [--backend ID] [--json] [--deadline-ms N] [--probe-budget-ms N]"],
      summary: ["List client-local Spaces and pane counts without the app"],
    },
    {
      name: "show",
      usage: ["dure spaces show <id-or-name> [--backend ID] [--json]"],
      summary: ["Inspect each pane's exact session generation and liveness"],
    },
  ],
});
