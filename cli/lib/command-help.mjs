// Help for a command group, from one table of its subcommands. `dure --help`,
// `dure <group> --help` and `dure <group> <subcommand> --help` render the same
// rows, and the group runs only the subcommands its table names, so none can
// be missing from its help or described differently in two places.
//
// A group is `{ command, title, rows, notes }`: `command` is what it is run as. Each row is one form of a
// subcommand: `name`, its `usage` lines (a continuation starts with spaces)
// and its optional `summary` lines; `unlisted` leaves it out of the group's listing.
// A subcommand with two forms has two rows of the same name. Each note is a
// paragraph `about` the subcommands it explains, or the whole group; groups
// that share a note list the same object, and a parent's help shows it once.
// A group may hold `groups`, child groups by the word that runs each, as
// `dure client` holds `pane`: its help lists theirs, and a word naming one
// asks that one. A group without a title starts at Usage. Its optional
// footer ends each subcommand's help.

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
    .flatMap(({ usage, summary: [first, ...more] = [] }) => {
      const lines = usage.map((line) => `  ${line}`);
      if (first === undefined) return lines;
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

/** The group's rows for the subcommands `names`, in the group's order. */
export const rowsNamed = (group, ...names) => group.rows.filter((row) => names.includes(row.name));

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

/** The group's listed rows, as `dure --help` lists them. */
export const formatGroupRows = (group) => formatCommandRows(listedRows(group));

/** The group's notes about the group, or about a subcommand `about` accepts. */
const notesAbout = (group, about) =>
  (group.notes ?? []).filter((note) => !note.about || note.about.some(about));

/** `text`, then `notes`, each its own paragraph. */
function withNotes(text, notes) {
  return [text, ...notes.map((note) => note.text)].join("\n\n");
}

/** Help over several groups, as their parent command's: `title`, every
 * group's listed rows, then the notes about them, each note once. */
function formatGroupsHelp(title, groups) {
  const usage = `${title ? title + "\n\n" : ""}Usage:\n${formatCommandRows(groups.flatMap(listedRows))}`;
  const notes = groups.flatMap((group) => {
    const rows = listedRows(group);
    return notesAbout(group, (name) => rows.some((row) => row.name === name));
  });
  return withNotes(usage, [...new Set(notes)]);
}

/** The child group `word` runs, if `group` holds one. */
export const childGroup = (group, word) =>
  group.groups && Object.hasOwn(group.groups, word) ? group.groups[word] : undefined;

/** The row that stands for a whole group in a listing: its subcommands, and
 * what its title says it does. */
export function groupRow(group) {
  const names = [...new Set(listedRows(group).map((row) => row.name))];
  const does = group.title.slice(group.title.indexOf(" — ") + " — ".length);
  return { usage: [`${group.command} <${names.join("|")}> ...`], summary: [`${does[0].toUpperCase()}${does.slice(1)}`] };
}

/** `dure <group> --help`: its title, its and its children's listed rows, and the notes about them. */
export const formatGroupHelp = (group) =>
  formatGroupsHelp(group.title, [group, ...Object.values(group.groups ?? {})]);

/** `dure <group> <name> --help`: the subcommand's rows and the notes about it. */
export function formatSubcommandHelp(group, name) {
  const usage = `Usage:\n${formatCommandRows(group.rows.filter((row) => row.name === name))}`;
  const help = withNotes(usage, notesAbout(group, (about) => about === name));
  return group.footer ? `${help}\n\n${group.footer}` : help;
}

/** The help that `args`, the words after the group's command, ask for: the
 * group's, one subcommand's, or undefined when they ask for none. `help` asks
 * only as the first word, `-h` and `--help` anywhere. */
export function commandGroupHelp(group, args) {
  const end = args.indexOf("--");
  const visible = end < 0 ? args : args.slice(0, end);
  const [first, ...rest] = visible;
  const named = HELP_WORDS.has(first) ? rest[0] : first;
  const child = childGroup(group, named);
  if (child) return commandGroupHelp(child, HELP_WORDS.has(first) ? [first, ...rest.slice(1)] : rest);
  if (first !== undefined && !HELP_WORDS.has(first) && !rest.some(isHelpFlag)) return undefined;
  return hasCommand(group, named) ? formatSubcommandHelp(group, named) : formatGroupHelp(group);
}
