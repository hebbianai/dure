// The `dure --help` lines for the commands that run, check and update a
// backend. Setting one up on a new server through the app is in
// `app-ssh-hosts.mjs`.

export const BACKEND_COMMANDS_HELP = `  dure backend status [--json] [--timeout-ms N] [--probe-budget-ms N]
                                      Read backend/Hmux status independently of the app
  dure backend health [--json] [--timeout-ms N] [--probe-budget-ms N]
                                      Status JSON; exit 0 ready, 1 degraded, 2 failure
  dure backend reconcile [--backend ID] [--json]
                                      Connect to a compatible owner; recover an unavailable local service
  dure backend activate [--backend ID] [--json]
                                      Activate this verified bundle through the managed replacement transaction
  dure backend update <ID> [--json]  Install this release's backend on the host profile ID reaches
  dure backend repin <ID> [--json]   Pin profile ID to the backend now running on its host
  dure backend prepare [--json]      Download the Claude chat runtime this host's agents need now
  dure server <status|health> ...  Compatibility alias for backend`;
