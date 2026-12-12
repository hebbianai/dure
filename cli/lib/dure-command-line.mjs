/** One token of a printed command. Names, paths and backend identity must
 * never become shell syntax, so anything but a plain word is quoted. */
export const quoteArgument = (arg) =>
  /^[A-Za-z0-9_./:-]+$/u.test(arg) ? arg : `'${arg.replaceAll("'", "'\\''")}'`;

/** A dure command line to print for a person to run. */
export const dureCommandLine = (args) => "dure " + args.map(quoteArgument).join(" ");
