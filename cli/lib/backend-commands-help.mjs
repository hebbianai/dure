// The `dure backend` commands, which run, check, install and update a backend,
// and the `dure --help` sections for them and for `dure profiles`: the
// commands that set up a server through the Dure app's SSH hosts, then the
// rest of each group.

import { APP_SSH_HOST_ID_SOURCE, CLIENT_HOST_COMMANDS, providerSignInNext } from "./app-ssh-hosts.mjs";
import { formatCommandRows } from "./command-help.mjs";
import { PROFILES_COMMANDS } from "./profiles-commands-help.mjs";

/** The `dure backend` subcommands; `dure server` is the same group. */
export const BACKEND_COMMANDS = Object.freeze({
  command: "dure backend",
  title: "dure backend — check, recover, install and update a Dure backend, on this computer or a server",
  rows: [
    {
      name: "status",
      usage: ["dure backend status [--json] [--timeout-ms N] [--probe-budget-ms N]"],
      summary: ["Read backend/Hmux status independently of the app"],
    },
    {
      name: "health",
      usage: ["dure backend health [--json] [--timeout-ms N] [--probe-budget-ms N]"],
      summary: ["Status JSON; exit 0 ready, 1 degraded, 2 failure"],
    },
    {
      name: "reconcile",
      usage: ["dure backend reconcile [--backend ID] [--json]"],
      summary: ["Connect to a compatible owner; recover an unavailable local service"],
    },
    {
      name: "activate",
      usage: ["dure backend activate [--backend ID] [--json]"],
      summary: ["Activate this verified bundle through the managed replacement transaction"],
    },
    {
      name: "install",
      usage: ["dure backend install <ID> --host <APP_SSH_HOST_ID> [--allow-downgrade] [--json]"],
      summary: ["Install this release's backend on that Linux host and add profile ID"],
    },
    {
      name: "update",
      usage: ["dure backend update <ID> [--json]"],
      summary: ["Install this release's backend on the host profile ID reaches"],
    },
    {
      name: "repin",
      usage: ["dure backend repin <ID> [--json]"],
      summary: ["Pin profile ID to the backend now running on its host"],
    },
    {
      name: "prepare",
      usage: ["dure backend prepare [--json]"],
      summary: ["Download the Claude chat runtime this host's agents need now"],
    },
    // A maintainer's offer of team chat for an internal trial (#1286), left
    // out of the listing and the docs on purpose.
    {
      name: "team-trial",
      usage: ["dure backend team-trial [offer|withdraw|status] [--json]"],
      summary: ["Offer team chat to this computer for an internal trial"],
      unlisted: true,
    },
  ],
  notes: [
    { about: ["install"], text: APP_SSH_HOST_ID_SOURCE },
    { about: ["install"], text: providerSignInNext() },
  ],
});

const rowsOf = (group, ...names) => group.rows.filter((row) => names.includes(row.name));

const SERVER_SETUP_ROWS = [
  ...CLIENT_HOST_COMMANDS.rows,
  ...rowsOf(BACKEND_COMMANDS, "install"),
  ...rowsOf(PROFILES_COMMANDS, "add", "remove"),
  {
    usage: ["dure client project add [PATH] [--space ID_OR_NAME | --space-id ID] [--host ID]"],
    summary: ["Add an app project, on that host with --host; creates no pane or worktree"],
  },
];

/** The `dure --help` section that groups the commands that set up a server. */
export const SERVER_SETUP_HELP = `Set up a server over SSH (needs the Dure app on this computer; it keeps the SSH host list):
${formatCommandRows(SERVER_SETUP_ROWS)}`;

/** A group's listed rows that "Set up a server" doesn't show. */
const restOf = (group) => group.rows.filter((row) => !row.unlisted && !SERVER_SETUP_ROWS.includes(row));

/** The `dure --help` lines for the other listed backend commands. */
export const BACKEND_COMMANDS_HELP = formatCommandRows([
  ...restOf(BACKEND_COMMANDS),
  { usage: ["dure server <command> ..."], summary: ["Compatibility alias for dure backend"] },
]);

/** The `dure --help` lines for the other listed profiles commands. */
export const PROFILES_COMMANDS_HELP = formatCommandRows(restOf(PROFILES_COMMANDS));
