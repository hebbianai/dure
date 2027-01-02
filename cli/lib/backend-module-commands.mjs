// Commands that live in their own module and reach the selected backend:
// `dure goal`, `dure claim`/`dure claims`, `dure owe`/`dure owes`,
// `dure reserve`/`dure reservations`, `dure storage` and `dure turn`.
// Each module parses its own arguments; a usage error it throws exits 2.

const COMMANDS = {
  goal: async (args, options) => {
    const { runGoalCommand } = await import("./goal-command.mjs");
    return (await runGoalCommand(args, options)) ? 0 : 2;
  },
  claim: async (args, options, name) => {
    const { runClaimCommand } = await import("./claim-command.mjs");
    return runClaimCommand(name, args, options);
  },
  owe: async (args, options, name) => {
    const { runOweCommand } = await import("./owe-command.mjs");
    return runOweCommand(name, args, options);
  },
  reserve: async (args, options, name) => {
    const { runReserveCommand } = await import("./reserve-command.mjs");
    return runReserveCommand(name, args, options);
  },
  storage: async (args, options) => {
    const { runStorageCommand } = await import("./storage-command.mjs");
    return runStorageCommand(args, options);
  },
  turn: async (args, options) => {
    const { runTurnCommand } = await import("./turn-command.mjs");
    return runTurnCommand(args, options);
  },
  quote: async (args, options) => {
    const { runQuoteCommand } = await import("./quote-command.mjs");
    return runQuoteCommand(args, options);
  },
};
COMMANDS.claims = COMMANDS.claim;
COMMANDS.owes = COMMANDS.owe;
COMMANDS.reservations = COMMANDS.reserve;

/** What `dure help` says of these commands, one block in its list. */
export const BACKEND_MODULE_HELP = `  dure claim [HOLDER] [--issue N] [--branch NAME] [--paths PATTERN...] [--check] [--json]
                                      Declare advisory work and report overlapping claims (Beta)
                                      --release --issue N drops one issue. --release drops all for the holder.
  dure claims [--repo PATH | --all] [--json]
                                      List who claimed which issue, branch and paths
  dure owe add --to <who> (--due <time> | --in <duration>) <text...>
                                      Record a durable commitment; wakes the owner when due
  dure owe [list] [--by <who>] [--to <who>] [--all] [--status open|done|cancelled|all] [--json]
  dure owe done|move|cancel|show <id> ...
                                      List, reschedule, complete, cancel or inspect commitments
  dure reserve <RESOURCE> --for <DURATION> [--from ISO] [--check] [--json]
                                      Reserve a named shared resource for a time window (or check availability)
  dure reservations [<RESOURCE>] [--json]
                                      List active/upcoming reservations, standing UTC blackouts and precedence
  dure storage [--project PROJECT] [--all] [--json]
                                      Free space and build output per project and worktree (Beta)
  dure storage reclaim [--project PROJECT] [--yes] [--json]
                                      List finished worktrees Dure created; --yes removes them, keeping branches
  dure turn [--] <command> [args...]
                                      Take turns running heavy builds and tests on this computer
  dure turn --list | --limit <N|auto> [--json]
                                      Show running/waiting heavy commands, or change the concurrency limit
  dure quote [show] <quote-id> [--backend ID] [--json]
                                      Verify a single-message quote of a person's words at source
  dure quote create <message-ref> [--backend ID] [--json]
                                      Mint a verifiable quote reference for a person's message or answered question`;

/** Every command name this module dispatches. */
export const BACKEND_MODULE_COMMAND_NAMES = Object.freeze(Object.keys(COMMANDS));

/** The command `dure NAME ...` or `dure help NAME` runs, or null. */
export function backendModuleCommand(cmd, rest) {
  const name = cmd === "help" ? rest[0] : cmd;
  if (typeof name !== "string" || !Object.hasOwn(COMMANDS, name)) return null;
  return { name, args: cmd === "help" ? ["--help"] : rest };
}

/** Runs the command and returns its exit status. */
export async function runBackendModuleCommand(
  { name, args },
  options,
  errorOutput = (text) => process.stderr.write(`${text}\n`),
) {
  try {
    return await COMMANDS[name](args, options, name);
  } catch (error) {
    errorOutput(error.message);
    return 2;
  }
}
