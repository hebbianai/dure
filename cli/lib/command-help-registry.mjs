// Registry of table-backed CLI command groups so `dure help <group> [sub...]`
// answers every group from the same table as `dure <group> --help` (#2100).

import { BACKEND_COMMANDS } from "./backend-commands-help.mjs";
import { CLIENT_COMMANDS } from "./client-commands-help.mjs";
import { commandGroupHelp, formatSubcommandHelp } from "./command-help.mjs";
import { INTEGRATION_COMMANDS } from "./integration-commands-help.mjs";
import { LEAD_COMMANDS } from "./lead-commands-help.mjs";
import { ORCH_COMMANDS } from "./orchestration-commands-help.mjs";
import { PROFILES_COMMANDS } from "./profiles-commands-help.mjs";
import { PROJECTS_COMMANDS } from "./projects-commands-help.mjs";
import { PROVIDER_DEFAULTS_COMMANDS } from "./provider-defaults-commands-help.mjs";
import { RUNS_COMMANDS } from "./runs-commands-help.mjs";
import { SCHEDULE_COMMANDS } from "./schedule-commands-help.mjs";
import { SESSIONS_COMMANDS } from "./sessions-commands-help.mjs";
import { SKILLS_COMMANDS } from "./skills-commands-help.mjs";
import { SPACES_COMMANDS } from "./spaces-commands-help.mjs";
import { WORKFLOW_COMMANDS } from "./workflow-commands-help.mjs";

const HELP_GROUPS = Object.freeze({
  backend: BACKEND_COMMANDS,
  server: BACKEND_COMMANDS,
  profiles: PROFILES_COMMANDS,
  client: CLIENT_COMMANDS,
  orchestration: ORCH_COMMANDS,
  orch: ORCH_COMMANDS,
  spaces: SPACES_COMMANDS,
  sessions: SESSIONS_COMMANDS,
  runs: RUNS_COMMANDS,
  skills: SKILLS_COMMANDS,
  lead: LEAD_COMMANDS,
  "provider-defaults": PROVIDER_DEFAULTS_COMMANDS,
  integration: INTEGRATION_COMMANDS,
  workflow: WORKFLOW_COMMANDS,
  projects: PROJECTS_COMMANDS,
  schedule: SCHEDULE_COMMANDS,
  schedules: SCHEDULE_COMMANDS,
});

const SUBCOMMAND_ALIASES = Object.freeze({
  ls: [SESSIONS_COMMANDS, "list"],
  list: [SESSIONS_COMMANDS, "list"],
  inspect: [SESSIONS_COMMANDS, "show"],
});

/** Answers `dure help <args...>` for any table-backed command group or alias,
 * or returns undefined when `args[0]` is not in the table registry. */
export function helpForCommandGroup(args) {
  const [name, ...rest] = args;
  if (!name) return undefined;
  if (Object.hasOwn(SUBCOMMAND_ALIASES, name)) {
    const [group, subcommand] = SUBCOMMAND_ALIASES[name];
    return formatSubcommandHelp(group, subcommand);
  }
  if (!Object.hasOwn(HELP_GROUPS, name)) return undefined;
  return commandGroupHelp(HELP_GROUPS[name], ["help", ...rest]);
}
