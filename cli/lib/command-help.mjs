// Help for a command group, from one table of its subcommands. `dure --help`,
// `dure <group> --help` and `dure <group> <subcommand> --help` render the same
// rows, and the group runs only the subcommands its table names, so none can
// be missing from its help or described differently in two places.
//
// A group is `{ command, title, rows, notes }`: `command` is what it is run as. Each row is one form of a
// subcommand: `name`, its `usage` lines (a continuation starts with spaces)
// and its `summary` lines; `unlisted` leaves it out of the group's listing.
// A subcommand with two forms has two rows of the same name. Each note is a
// paragraph `about` the subcommands it explains, or the whole group.

/** The column a row's description starts at, as `dure --help` lays it out. */
const DESCRIPTION_COLUMN = 38;
const HELP_WORDS = new Set(["help", "-h", "--help"]);
const isHelpFlag = (word) => word === "-h" || word === "--help";

/** Rows as `dure --help` lists them: usage lines indented two spaces, the
 * first description line beside the last usage line where it fits, the
 * other lines under it at the description column. */
export function formatCommandRows(rows) {
  const indent = " ".repeat(DESCRIPTION_COLUMN);
  return rows
    .flatMap(({ usage, summary: [first, ...more] }) => {
      const lines = usage.map((line) => `  ${line}`);
      const last = lines.pop();
      const beside = last.length + 2 <= DESCRIPTION_COLUMN;
      return [
        ...lines,
        ...(beside ? [`${last.padEnd(DESCRIPTION_COLUMN)}${first}`] : [last, `${indent}${first}`]),
        ...more.map((line) => `${indent}${line}`),
      ];
    })
    .join("\n");
}

/** Whether the group runs subcommand `name`. */
export const hasCommand = (group, name) => group.rows.some((row) => row.name === name);

/** Why the group refuses `name`, a subcommand it doesn't run, and what it runs. */
export const unknownCommand = (group, name) =>
  `Unknown command: ${group.command} ${name}\n\n${formatGroupHelp(group)}`;

/** The usage of subcommand `name`, to follow `Usage: `. */
export function commandUsage(group, name) {
  return group.rows
    .filter((row) => row.name === name)
    .flatMap((row) => row.usage)
    .join("\n       ");
}

const listedRows = (group) => group.rows.filter((row) => !row.unlisted);

/** The notes about the group, or about a subcommand `about` accepts, each
 * its own paragraph. */
function notesAbout(group, about) {
  return (group.notes ?? [])
    .filter((note) => !note.about || note.about.some(about))
    .map((note) => note.text)
    .join("\n\n");
}

const withNotes = (text, notes) => (notes ? `${text}\n\n${notes}` : text);

/** The group's listed usage lines alone, as its parent command's help lists them. */
export function formatUsageLines(group) {
  return listedRows(group)
    .flatMap((row) => row.usage)
    .map((line) => `  ${line}`)
    .join("\n");
}

/** The notes about the group's listed subcommands, as its parent command's help carries them. */
export function formatGroupNotes(group) {
  const rows = listedRows(group);
  return notesAbout(group, (name) => rows.some((row) => row.name === name));
}

/** `dure <group> --help`: its title, its listed rows and the notes about them. */
export function formatGroupHelp(group) {
  const usage = `${group.title}\n\nUsage:\n${formatCommandRows(listedRows(group))}`;
  return withNotes(usage, formatGroupNotes(group));
}

/** `dure <group> <name> --help`: the subcommand's rows and the notes about it. */
export function formatSubcommandHelp(group, name) {
  const usage = `Usage:\n${formatCommandRows(group.rows.filter((row) => row.name === name))}`;
  return withNotes(usage, notesAbout(group, (about) => about === name));
}

/** The help that `args`, the words after the group's command, ask for: the
 * group's, one subcommand's, or undefined when they ask for none. `help` asks
 * only as the first word, `-h` and `--help` anywhere. */
export function commandGroupHelp(group, args) {
  const [first, ...rest] = args;
  const named = HELP_WORDS.has(first) ? rest[0] : first;
  if (first !== undefined && !HELP_WORDS.has(first) && !rest.some(isHelpFlag)) return undefined;
  return hasCommand(group, named) ? formatSubcommandHelp(group, named) : formatGroupHelp(group);
}
