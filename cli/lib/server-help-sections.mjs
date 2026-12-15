// The `dure --help` sections for backends and servers, from the groups'
// tables: the commands that set up a server through the Dure app's SSH hosts,
// then the rest of the backend and profiles groups. Each row shows once.

import { CLIENT_HOST_COMMANDS } from "./app-ssh-hosts.mjs";
import { BACKEND_COMMANDS } from "./backend-commands-help.mjs";
import { formatCommandRows } from "./command-help.mjs";
import { PROFILES_COMMANDS } from "./profiles-commands-help.mjs";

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
