// The contributor guides name pnpm commands, and CONTRIBUTING.md's repository
// map names each directory's main check (mainChecks). These rules keep both true to the
// repository, so a renamed script or a moved check fails the documentation
// checks instead of misleading a reader.
import { PUSH_GATE_SCRIPTS } from "./push-gate-contract.mjs";

// pnpm's own commands, which the guides name next to package scripts.
const PNPM_COMMANDS = new Set(["exec", "install"]);
// The main check of a directory whose files select no check, such as docs.
const NO_CHECK = "none";
const SCOPE_OF_SCRIPT = new Map(
  Object.entries(PUSH_GATE_SCRIPTS).map(([scope, script]) => [script, scope]),
);

/** The text of every fenced code block and inline code span. */
function codeTexts(markdown) {
  const texts = [];
  const prose = markdown.replace(/^```[^\n]*\n([\s\S]*?)^```/gm, (_, block) => {
    texts.push(block);
    return "";
  });
  for (const [, span] of prose.matchAll(/`([^`\n]+)`/g)) texts.push(span);
  return texts;
}

/** Every `pnpm` package script named in the document's code. */
export function namedPnpmScripts(markdown) {
  const named = [];
  for (const text of codeTexts(markdown)) {
    for (const [, rest] of text.matchAll(/(?:^|[\s;&|(])pnpm\s+([^\n;&|)]*)/g)) {
      const words = rest.trim().split(/\s+/);
      const directory = words[0] === "--dir" ? words[1] : ".";
      const name = words[0] === "--dir" ? words[2] : words[0];
      if (!name || name.startsWith("-") || PNPM_COMMANDS.has(name)) continue;
      named.push({ directory, name });
    }
  }
  return named;
}

/** The rows of the `## Repository map` table: a directory and its main check script, or null. */
export function repositoryMapRows(markdown) {
  const section = markdown
    .split(/^## /m)
    .find((part) => part.startsWith("Repository map\n"));
  if (!section) return [];
  return section.split("\n").flatMap((line) => {
    const row = line.match(/^\| \[([^\]]+)\]\([^)]*\) \|.*\| ([^|]+) \|$/);
    if (!row) return [];
    const command = row[2].match(/^`pnpm ([^`\s]+)`$/);
    return [{ directory: row[1], script: command ? command[1] : null }];
  });
}

/** How many of these paths select each check; NO_CHECK counts paths that select none. */
export function selectionCounts(paths, classify) {
  const counts = new Map();
  for (const path of paths) {
    const scopes = classify([path]);
    for (const scope of scopes.length > 0 ? scopes : [NO_CHECK]) {
      counts.set(scope, (counts.get(scope) ?? 0) + 1);
    }
  }
  return counts;
}

/**
 * A directory's main checks: of the checks the most of its files select, those
 * for which it holds the largest share of all the repository's files selecting
 * them. A crate that everything links is selected with its consumers' checks
 * too; the share picks its own.
 */
export function mainChecks(directoryCounts, repositoryCounts) {
  const most = Math.max(0, ...directoryCounts.values());
  const tied = [...directoryCounts.keys()].filter(
    (scope) => directoryCounts.get(scope) === most,
  );
  const share = (scope) =>
    directoryCounts.get(scope) / repositoryCounts.get(scope);
  const largest = Math.max(...tied.map(share));
  return new Set(tied.filter((scope) => share(scope) === largest));
}

function scriptExists(scripts, name) {
  if (!name.includes("*")) return Object.hasOwn(scripts, name);
  const escaped = name
    .split("*")
    .map((part) => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  const pattern = new RegExp(`^${escaped.join(".*")}$`);
  return Object.keys(scripts).some((script) => pattern.test(script));
}

function checkName(scope) {
  return scope === NO_CHECK ? "None" : `pnpm ${PUSH_GATE_SCRIPTS[scope]}`;
}

/**
 * What the documents say that the repository contradicts, one sentence each.
 * `packageScripts` maps a `pnpm --dir` directory ("." for the root) to its
 * scripts; `classify` is the push gate classifier; `mapDocument` must hold the
 * repository map.
 */
export function contributorDocProblems({
  documents,
  mapDocument,
  packageScripts,
  trackedPaths,
  classify,
}) {
  const problems = [];
  if (repositoryMapRows(documents[mapDocument] ?? "").length === 0) {
    problems.push(`${mapDocument}: found no \`## Repository map\` table.`);
  }
  const repositoryCounts = selectionCounts(trackedPaths, classify);
  for (const [file, markdown] of Object.entries(documents)) {
    for (const { directory, name } of namedPnpmScripts(markdown)) {
      const scripts = packageScripts[directory];
      const manifest =
        directory === "." ? "package.json" : `${directory}/package.json`;
      if (!scripts) {
        problems.push(`${file}: \`pnpm --dir ${directory}\` names no package of this repository.`);
      } else if (!scriptExists(scripts, name)) {
        problems.push(`${file}: \`pnpm ${name}\` is not a script in ${manifest}.`);
      }
    }
    for (const { directory, script } of repositoryMapRows(markdown)) {
      const listed = script === null ? NO_CHECK : SCOPE_OF_SCRIPT.get(script);
      const paths = trackedPaths.filter((path) => path.startsWith(directory));
      if (listed === undefined) {
        problems.push(`${file}: the repository map gives ${directory} \`pnpm ${script}\`, which is not a check \`pnpm gate:scope\` lists.`);
      } else if (paths.length === 0) {
        problems.push(`${file}: the repository map lists ${directory}, which holds no tracked file.`);
      } else {
        const expected = mainChecks(
          selectionCounts(paths, classify),
          repositoryCounts,
        );
        if (!expected.has(listed)) {
          problems.push(`${file}: the repository map gives ${directory} the main check ${checkName(listed)}, but its main check is ${[...expected].map(checkName).join(" or ")}.`);
        }
      }
    }
  }
  return problems;
}
