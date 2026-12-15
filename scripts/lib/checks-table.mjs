// CONTRIBUTING.md's checks table names, for each suite that `pnpm gate:scope`
// lists, the job of the public checks it selects, where that job runs for a
// pull request and what to write in it. These rules hold it to the CI plan
// (scripts/public-ci.mjs) and to the workflows, so a suite that gains a job, or
// a job that moves into the merge queue, fails the documentation checks until
// the table says so.

const HEADER = /^\| Suites `pnpm gate:scope` lists \|/;
// The plan outputs of the jobs every code change runs, and of the job that
// lints the Hmux and desktop code on Linux.
const CODE_CHECKS = "runCodeChecks";
const LINUX_LINTS = "runLinuxLints";
// A workflow chained after another with workflow_run runs for its pull
// requests too.
const PULL_REQUEST_EVENTS = new Set([
  "pull_request",
  "pull_request_target",
  "merge_group",
  "workflow_run",
]);
const PNPM_SCRIPT = /(?:^|[\s;&|(])pnpm\s+(?:run\s+)?([\w:-]+)/g;
const SCRIPT_FILE = /(?:^|[^\w./-])(?:\.\/)?((?:scripts|tools|cli)\/[\w./-]+\.(?:mjs|js|sh|py))/g;
const isTest = (path) => /\.test\.[cm]?js$/.test(path);

const codeSpans = (text) => [...text.matchAll(/`([^`\n]+)`/g)].map(([, span]) => span);
const escape = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const sameSet = (names, expected) =>
  names.length === expected.size && names.every((name) => expected.has(name));
const listed = (names) => ([...names].length > 0 ? [...names].join(", ") : "none");
const quoted = (suites) => suites.map((suite) => `\`${suite}\``).join(", ");
const selects = (suites) => (suites.length === 1 ? "selects" : "select");

/**
 * The table whose first header is "Suites `pnpm gate:scope` lists": each
 * row's suites, its jobs ([] for "None") and where they run. `leftOut` holds
 * the suites that the paragraph right after the table names: those the jobs
 * leave out. Null without the table.
 */
export function checksTable(markdown) {
  const lines = markdown.split("\n");
  const header = lines.findIndex((line) => HEADER.test(line));
  if (header < 0) return null;
  const rows = [];
  let at = header + 2;
  for (; at < lines.length && lines[at].startsWith("|"); at += 1) {
    const [suites = "", jobs = "", where = ""] = lines[at]
      .replace(/^\|/, "")
      .replace(/\|\s*$/, "")
      .split("|")
      .map((cell) => cell.trim());
    rows.push({
      suites: codeSpans(suites),
      jobs: jobs === "None" ? [] : jobs.split(",").map((job) => job.trim()),
      where,
    });
  }
  while (at < lines.length && lines[at].trim() === "") at += 1;
  const paragraph = [];
  for (; at < lines.length && lines[at].trim() !== ""; at += 1) paragraph.push(lines[at]);
  const leftOut = codeSpans(paragraph.join(" ")).filter((span) => span.startsWith("verify:push:"));
  return { rows, leftOut };
}

/**
 * A workflow's job names, without a matrix suffix such as " (shard ...)", and
 * by the plan outputs their `if:` reads: `needs.plan.outputs.run_hmux_checks`
 * is the plan's runHmuxChecks.
 */
export function workflowJobs(yaml) {
  const names = new Set();
  const byOutput = new Map();
  const lines = yaml.split("\n");
  let job = null;
  const finish = () => {
    if (!job?.name) return;
    const name = job.name.replace(/^["']|["']$/g, "").replace(/\s*\([^()]*\)$/, "");
    names.add(name);
    for (const [, output] of job.condition.join(" ").matchAll(/needs\.plan\.outputs\.(\w+)/g)) {
      const key = output.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
      if (!byOutput.has(key)) byOutput.set(key, new Set());
      byOutput.get(key).add(name);
    }
  };
  for (const line of lines.slice(lines.findIndex((line) => /^jobs:\s*$/.test(line)) + 1)) {
    if (/^\S/.test(line)) break;
    if (/^ {2}[\w-]+:\s*$/.test(line)) {
      finish();
      job = { name: null, condition: [], inCondition: false };
      continue;
    }
    if (!job) continue;
    const key = line.match(/^ {4}([\w-]+):(.*)$/);
    if (key) {
      job.inCondition = key[1] === "if";
      if (key[1] === "name") job.name = key[2].trim();
      if (job.inCondition) job.condition.push(key[2]);
    } else if (job.inCondition && /^ {5,}\S/.test(line)) {
      job.condition.push(line);
    }
  }
  finish();
  return { names, byOutput };
}

/** The events a workflow's `on:` names: inline, as a mapping or as a sequence. */
function workflowEvents(yaml) {
  const lines = yaml.split("\n");
  const at = lines.findIndex((line) => /^["']?on["']?\s*:/.test(line));
  if (at < 0) return [];
  const inline = lines[at].replace(/^["']?on["']?\s*:/, "").replace(/(?:^|\s)#.*$/, "").trim();
  if (inline) return inline.match(/[A-Za-z_][\w-]*/g) ?? [];
  const events = [];
  let indent = null;
  for (const line of lines.slice(at + 1)) {
    if (line.trim() === "" || /^\s*#/.test(line)) continue;
    const [, space, item, event] = line.match(/^(\s*)(- )?["']?([\w-]*)/);
    if (space.length === 0 && !item) break;
    indent ??= space.length;
    if (space.length === indent && event) events.push(event);
  }
  return events;
}

/**
 * The workflows (path to text) that run for a pull request or a merge queue
 * entry, with the reusable workflows they call.
 */
export function pullRequestWorkflows(workflows) {
  const found = new Set(
    Object.keys(workflows).filter((path) =>
      workflowEvents(workflows[path]).some((event) => PULL_REQUEST_EVENTS.has(event)),
    ),
  );
  const unread = [...found];
  while (unread.length > 0) {
    const path = unread.pop();
    for (const [, called] of workflows[path].matchAll(/uses:\s*["']?\.\/(\.github\/workflows\/[\w.-]+)/g)) {
      if (Object.hasOwn(workflows, called) && !found.has(called)) {
        found.add(called);
        unread.push(called);
      }
    }
  }
  return [...found].sort();
}

/**
 * The package scripts that these scripts run, themselves included, with the
 * Cargo manifests and the script files (tests aside) they name.
 */
function reachedFrom(starts, packageScripts) {
  const scripts = new Set();
  const manifests = new Set();
  const files = new Set();
  const unread = [...starts];
  while (unread.length > 0) {
    const name = unread.pop();
    if (scripts.has(name) || !Object.hasOwn(packageScripts, name)) continue;
    scripts.add(name);
    const body = packageScripts[name];
    for (const [, next] of body.matchAll(PNPM_SCRIPT)) unread.push(next);
    for (const [, manifest] of body.matchAll(/--manifest-path[ =]([^\s"']+)/g)) manifests.add(manifest);
    for (const [, file] of body.matchAll(SCRIPT_FILE)) if (!isTest(file)) files.add(file);
  }
  return { scripts, manifests, files };
}

/**
 * What only this suite runs, for each suite: the package scripts it reaches,
 * the script files they run and the directories of the Cargo manifests they
 * name, less those that another suite reaches too. A workflow that names one
 * of them runs (part of) the suite.
 */
export function suiteMarkers(suiteScripts, packageScripts) {
  const reached = Object.entries(suiteScripts).map(([scope, script]) => [
    scope,
    reachedFrom([script], packageScripts),
  ]);
  return new Map(
    reached.map(([scope, own]) => {
      const others = reached.filter(([other]) => other !== scope).map(([, other]) => other);
      const only = (kind) => [...own[kind]].filter((item) => !others.some((other) => other[kind].has(item)));
      return [
        scope,
        {
          scripts: only("scripts"),
          files: only("files"),
          crates: only("manifests").map((manifest) => manifest.replace(/\/?Cargo\.toml$/, "")),
        },
      ];
    }),
  );
}

const namesScript = (text, name) => new RegExp(`(?<![\\w:-])${escape(name)}(?![\\w:-])`).test(text);
const namesFile = (text, path) => new RegExp(`(?<![\\w-])(?:\\./)?${escape(path)}(?![\\w./-])`).test(text);
// A crate's directory, alone or at the start of a path, also after "./" or
// a GitHub expression such as `${{ github.workspace }}/`; not a script name
// such as `hmux:test` or a file such as `hmux.md`. A dependency audit reads a
// crate's Cargo.lock without running its suite.
const namesCrate = (text, crate) =>
  new RegExp(`(?:^|[^\\w./-]|\\}/)(?:\\./)?${escape(crate)}(?!/Cargo\\.lock)(?![\\w.:-])`, "m").test(text);

/**
 * How this workflow runs part of the suite these markers belong to, or null:
 * by naming one of its scripts, files or crates, or through a package script
 * or a script file it runs that names one of its crates.
 */
function runsSuite(text, { scripts, files, crates }, packageScripts, readFile) {
  const script = scripts.find((name) => namesScript(text, name));
  if (script) return `names ${script}`;
  const file = files.find((path) => namesFile(text, path));
  if (file) return `names ${file}`;
  const crate = crates.find((name) => namesCrate(text, name));
  if (crate) return `names ${crate}`;
  const started = [...text.matchAll(PNPM_SCRIPT)].map(([, name]) => name);
  const reached = reachedFrom(started, packageScripts);
  for (const name of reached.scripts) {
    if (scripts.includes(name)) return `runs \`pnpm ${name}\``;
    const inScript = crates.find((crate) => namesCrate(packageScripts[name], crate));
    if (inScript) return `runs \`pnpm ${name}\`, which names ${inScript}`;
  }
  const runFiles = new Set(reached.files);
  for (const [, path] of text.matchAll(SCRIPT_FILE)) if (!isTest(path)) runFiles.add(path);
  for (const path of runFiles) {
    const source = readFile(path);
    const inFile = source === null ? undefined : crates.find((crate) => namesCrate(source, crate));
    if (inFile) return `runs ${path}, which names ${inFile}`;
  }
  return null;
}

/**
 * What the checks table in `markdown` says that the plan and the workflows
 * contradict, one sentence each. `plan` holds public-ci.mjs's RUST_JOB_SCOPES,
 * HOSTED_MACOS_JOBS, PARTLY_MACOS_JOBS and LINUX_LINTED_JOBS; `workflows` maps
 * each workflow's path to its text, `publicWorkflow` is the text of the public
 * checks, and `readFile` returns a repository file's text or null.
 */
export function checksTableProblems({
  file,
  markdown,
  suiteScripts,
  packageScripts,
  plan,
  publicWorkflow,
  workflows,
  readFile = () => null,
}) {
  const table = checksTable(markdown);
  if (!table) {
    return [`${file}: found no checks table (its first column is "Suites \`pnpm gate:scope\` lists").`];
  }
  const problems = [];
  const scopeOf = new Map(Object.entries(suiteScripts).map(([scope, script]) => [script, scope]));
  const jobs = workflowJobs(publicWorkflow);
  const jobsOf = (output) => [...(jobs.byOutput.get(output) ?? [])];
  const codeJobs = new Set(jobsOf(CODE_CHECKS));
  const jobKeysOf = (scope) =>
    Object.keys(plan.rustJobScopes).filter((key) => plan.rustJobScopes[key].includes(scope));

  for (const script of Object.values(suiteScripts)) {
    const rows = table.rows.filter((row) => row.suites.includes(script)).length;
    if (rows !== 1) problems.push(`${file}: the checks table lists \`${script}\` in ${rows} rows instead of one.`);
  }
  for (const key of Object.keys(plan.rustJobScopes).filter((key) => jobsOf(key).length === 0)) {
    problems.push(`${file}: no job of the public checks runs on the plan's ${key}.`);
  }

  // Each suite the table or the paragraph says no job runs, and who says so.
  const claims = new Map();
  for (const row of table.rows) {
    const known = row.suites.filter((suite) => scopeOf.has(suite));
    for (const suite of row.suites.filter((suite) => !scopeOf.has(suite))) {
      problems.push(`${file}: the checks table lists \`${suite}\`, which is not a suite \`pnpm gate:scope\` lists.`);
    }
    for (const job of row.jobs.filter((job) => !jobs.names.has(job))) {
      problems.push(`${file}: the checks table names the job ${job}, which the public checks don't have.`);
    }
    const given = row.jobs.length > 0 ? `the jobs ${row.jobs.join(", ")}` : "no job";
    // The suites whose selected jobs differ from the row's, grouped by those jobs.
    const wrong = new Map();
    const macos = [];
    const partly = [];
    for (const suite of known) {
      const keys = jobKeysOf(scopeOf.get(suite));
      const expected = new Set(keys.flatMap(jobsOf));
      if (keys.some((key) => plan.linuxLintedJobs.includes(key))) {
        for (const job of jobsOf(LINUX_LINTS)) expected.add(job);
      }
      const matches = keys.length > 0 ? sameSet(row.jobs, expected) : row.jobs.length === 0 || sameSet(row.jobs, codeJobs);
      if (!matches) {
        const what = keys.length > 0 ? listed(expected) : `only the jobs every code change runs: ${listed(codeJobs)}`;
        wrong.set(what, [...(wrong.get(what) ?? []), suite]);
      }
      if (keys.some((key) => plan.hostedMacosJobs.includes(key))) macos.push(suite);
      if (keys.some((key) => plan.partlyMacosJobs.includes(key))) partly.push(suite);
    }
    for (const [what, suites] of wrong) {
      problems.push(`${file}: the checks table gives ${quoted(suites)} ${given}, but ${suites.length === 1 ? "it selects" : "they select"} ${what}.`);
    }
    if (known.length === 0) continue;
    if (macos.length > 0 && !/merge queue/.test(row.where)) {
      problems.push(`${file}: the checks table doesn't say that the merge queue runs a job that ${quoted(macos)} ${selects(macos)}.`);
    } else if (macos.length === 0 && /merge queue/.test(row.where)) {
      problems.push(`${file}: the checks table says that the merge queue runs a job that ${quoted(known)} ${selects(known)}, but none of those jobs needs a hosted macOS runner.`);
    }
    if (partly.length > 0 && !/Linux and Windows/.test(row.where)) {
      problems.push(`${file}: the checks table doesn't say that a job that ${quoted(partly)} ${selects(partly)} runs on Linux and Windows for the pull request.`);
    } else if (partly.length === 0 && macos.length > 0 && /Linux and Windows/.test(row.where)) {
      problems.push(`${file}: the checks table says that a job that ${quoted(macos)} ${selects(macos)} runs on Linux and Windows for the pull request, but it runs only on macOS.`);
    }
    if ((row.jobs.length === 0) !== /^Don't run/.test(row.where)) {
      problems.push(
        row.jobs.length === 0
          ? `${file}: the checks table gives ${quoted(known)} no job but doesn't say "Don't run".`
          : `${file}: the checks table gives ${quoted(known)} ${given} but says "Don't run".`,
      );
    }
    if (row.jobs.length === 0) for (const suite of known) claims.set(suite, "the checks table says no job runs");
  }
  for (const suite of table.leftOut) {
    if (!scopeOf.has(suite)) {
      problems.push(`${file}: the paragraph after the checks table names \`${suite}\`, which is not a suite \`pnpm gate:scope\` lists.`);
    } else if (!claims.has(suite)) {
      claims.set(suite, "the paragraph after the checks table says the jobs leave out");
    }
  }

  const markers = suiteMarkers(suiteScripts, packageScripts);
  const runForPullRequests = pullRequestWorkflows(workflows);
  for (const [suite, claim] of claims) {
    const own = markers.get(scopeOf.get(suite));
    if (own.scripts.length + own.files.length + own.crates.length === 0) {
      problems.push(`${file}: ${claim} \`${suite}\`, but no package script, file or crate is that suite's alone, so the check can't tell.`);
      continue;
    }
    for (const path of runForPullRequests) {
      const how = runsSuite(workflows[path], own, packageScripts, readFile);
      if (how) problems.push(`${file}: ${claim} \`${suite}\`, but ${path}, which runs for pull requests, ${how}.`);
    }
  }
  return problems;
}
