// The comment the release check of the account-switch acceptance run (#2675)
// leaves on its issue. The run's files come from a job that ran provider
// code, so they are data: only known case names and outcomes are taken, each
// text is one bounded line, and the table goes in a code block. Pure.
import { CASES, OUTCOMES } from "./switch-acceptance-cases.mjs";
import { verdictLine } from "./switch-acceptance-verdict.mjs";

const DETAIL_LIMIT = 300;
const VERSION_LIMIT = 60;
const NAMES = new Set(CASES.map(({ name }) => name));
const PROVIDERS = ["claude", "codex"];
/** How the case job can end, as GitHub names a job's result. */
const ENDINGS = new Map([
  ["success", "ended"], ["failure", "failed"], ["cancelled", "was cancelled or ran out of time"], ["skipped", "did not run"],
]);

/** `text` as one line of at most `limit` characters that can't end a code
 * block; "" for anything that isn't a string. */
function line(text, limit) {
  if (typeof text !== "string") return "";
  const flat = text.replace(/[\u0000-\u001f\u007f]+/gu, " ").replaceAll("`", "'").trim();
  return flat.length > limit ? `${flat.slice(0, limit - 1)}…` : flat;
}

/** A version the way a person reads it, or "unknown". */
function version(value) {
  const text = line(value, VERSION_LIMIT);
  return /^[\w .,()+-]+$/u.test(text) ? text : "unknown";
}

/** The provider versions a run names: what each said it was, else what npm
 * installed (`installed`, also when the cases never ran), else "unknown". */
export function providerVersions(results, installed) {
  return Object.fromEntries(PROVIDERS.map((provider) => {
    const said = version(results?.providers?.[provider]);
    return [provider, said === "unknown" ? version(installed?.[provider]) : said];
  }));
}

/** The table in `value` (a parsed results.json): `{ dure, cases }`, with only
 * known cases, each once, in the run's order. Null when it holds no table. */
export function readTable(value) {
  if (!Array.isArray(value?.cases)) return null;
  const cases = [];
  for (const entry of value.cases) {
    if (!NAMES.has(entry?.name) || !OUTCOMES.includes(entry?.outcome)) continue;
    if (cases.some(({ name }) => name === entry.name)) continue;
    cases.push({ name: entry.name, outcome: entry.outcome, detail: line(entry.detail, DETAIL_LIMIT) });
  }
  if (cases.length === 0) return null;
  const dure = line(value.dure, VERSION_LIMIT);
  return { dure: /^\d+\.\d+\.\d+(\+[0-9a-f]+)?$/u.test(dure) ? dure : "unknown", cases };
}

/** The cases whose outcome differs between two tables, or that only one has. */
export function changedLines(previous, current) {
  const before = new Map(previous.cases.map(({ name, outcome }) => [name, outcome]));
  const after = new Map(current.cases.map(({ name, outcome }) => [name, outcome]));
  return CASES.map(({ name }) => ({ name, before: before.get(name) ?? null, after: after.get(name) ?? null }))
    .filter(({ before: was, after: is }) => was !== is);
}

const shown = (outcome) => (outcome ? outcome.toUpperCase().replace("_", " ") : "not run");

/**
 * The comment for one run, or null when no line changed since the last run.
 * `release`: the tag it tested; `releaseRun`: the ID of the Release run, which
 * names it when the tag is unknown; `ended`: the case job's result; `runUrl`:
 * this run; `current` and `previous`: tables from readTable (null when that run
 * left none; `previous` undefined when there is no earlier run); `providers`:
 * from providerVersions. A run without a table always comments, and so does
 * the first one: a broken run must not read as "nothing changed".
 */
export function reportComment({ release, releaseRun, ended, runUrl, current, previous, providers }) {
  const tag = /^v\d+\.\d+\.\d+$/u.test(release ?? "") ? release
    : /^\d+$/u.test(releaseRun ?? "") ? `the release of run ${releaseRun}` : "a release this run could not name";
  const run = /^https:\/\/github\.com\/hebbianai\/dure\/actions\/runs\/\d+$/u.test(runUrl ?? "") ? runUrl : null;
  // In code spans, which version() keeps free of backticks: shown, never read.
  const versions = PROVIDERS.map((provider) => `\`${provider} ${providers[provider]}\``).join(", ");
  const head = `**Account-switch acceptance, ${tag}** (${versions})`;
  const link = run ? `\n\nRun: ${run}` : "";
  if (!current) {
    const how = ENDINGS.get(ended) ?? "ended";
    return `${head}: **no table.** The case job ${how} before it wrote one.${link}\n`;
  }
  let why;
  if (previous === undefined) why = "the first table of this check.";
  else if (previous === null) why = "the last run left no table.";
  else {
    const changes = changedLines(previous, current);
    if (changes.length === 0) return null;
    why = `changed since the last run (${previous.dure}):\n` +
      changes.map(({ name, before, after }) => `- \`${name}\`: ${shown(before)} → ${shown(after)}`).join("\n");
  }
  const table = current.cases.map(({ name, outcome, detail }) => verdictLine(name, { outcome, detail })).join("\n");
  return `${head}, Dure ${current.dure}: ${why}\n\n\`\`\`\n${table}\n\`\`\`${link}\n`;
}
