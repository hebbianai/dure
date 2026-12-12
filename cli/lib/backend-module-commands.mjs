// Commands that live in their own module and reach the selected backend:
// `dure goal`, `dure claim`/`dure claims` and `dure storage`. Each module
// parses its own arguments; a usage error it throws exits 2.

const COMMANDS = {
  goal: async (args, options) => {
    const { runGoalCommand } = await import("./goal-command.mjs");
    return (await runGoalCommand(args, options)) ? 0 : 2;
  },
  claim: async (args, options, name) => {
    const { runClaimCommand } = await import("./claim-command.mjs");
    return runClaimCommand(name, args, options);
  },
  storage: async (args, options) => {
    const { runStorageCommand } = await import("./storage-command.mjs");
    return runStorageCommand(args, options);
  },
};
COMMANDS.claims = COMMANDS.claim;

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
