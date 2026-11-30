/** A dure command line to print for a person to run. Every token is quoted:
 * names, paths and backend identity must never become shell syntax. */
export const dureCommandLine = (args) =>
  "dure " + args.map((arg) => `'${arg.replaceAll("'", "'\\''")}'`).join(" ");
