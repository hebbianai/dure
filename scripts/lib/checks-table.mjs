// CONTRIBUTING.md's checks table names, for each suite that `pnpm gate:scope`
// can list, the jobs that run it, where they run for a pull request and what
// to write in it. These rules hold it to the CI plan (scripts/public-ci.mjs) and
// to the workflows, so a suite that gains a job, or a job that moves into the
// merge queue, fails the documentation checks until the table says so.

const HEADER = /^\| Suites `pnpm gate:scope` lists \|/;
// The plan outputs of the jobs every code change runs, and of the job that
// lints the Hmux and desktop code on Linux.
const CODE_CHECKS = "runCodeChecks";
const LINUX_LINTS = "runLinuxLints";
// A workflow chained after another with workflow_run runs for its pull
// requests too; one that runs only on merge_group runs only in the queue.
const PULL_REQUEST_EVENTS = new Set([
  "pull_request",
  "pull_request_target",
  "merge_group",
  "workflow_run",
]);
const ON_THE_PULL_REQUEST = new Set(["pull_request", "pull_request_target", "workflow_run"]);
const PNPM_SCRIPT = /(?:^|[\s;&|(])pnpm\s+(?:run\s+)?([\w:-]+)/g;
// A script file by its path from the repository root, also after "./", an
// expression such as `${{ github.workspace }}/`, a variable such as
// `$repo_root/` or a command substitution such as `$(git rev-parse ...)/`.
const SCRIPT_FILE =
  /(?:^|[^\w./$-]|\}\/|\)\/|\$\w+\/)(?:\.\/)?((?:[\w-][\w.-]*\/)+[\w.-]+\.(?:mjs|cjs|js|sh|py))(?![\w./-])/g;
const CALLED_WORKFLOW = /uses:\s*["']?\.\/(\.github\/workflows\/[\w.-]+)/g;
const CARGO = /(?:\brustup\s+run\s+([\w.-]+)\s+)?\bcargo\s+(\+[\w.-]+\s+)?[\w-]+([^\n&|;]*)/g;
const isTest = (path) => /\.test\.[cm]?js$/.test(path);
// Files whose commands are followed. A JavaScript or Python file mixes the
// commands it runs with messages and imports, so only its name counts.
const isFollowed = (path) => /\.(?:ya?ml|sh)$/.test(path);

const codeSpans = (text) => [...text.matchAll(/`([^`\n]+)`/g)].map(([, span]) => span);
const escape = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const sameSet = (names, expected) =>
  names.length === expected.size && names.every((name) => expected.has(name));
const listed = (names) => ([...names].length > 0 ? [...names].join(", ") : "none");
const quoted = (suites) => suites.map((suite) => `\`${suite}\``).join(", ");
const selects = (suites) => (suites.length === 1 ? "selects" : "select");
// A job's name as GitHub groups it: without a matrix suffix such as " (shard ...)".
const jobName = (name) => name.replace(/^["']|["']$/g, "").replace(/\s*\([^()]*\)$/, "");

/** The YAML without its top-level `on:` block, whose path filters run nothing. */
function withoutOn(lines) {
  const at = lines.findIndex((line) => /^["']?on["']?\s*:/.test(line));
  if (at < 0) return lines;
  let end = at + 1;
  while (end < lines.length && !/^\S/.test(lines[end])) end += 1;
  return [...lines.slice(0, at), ...lines.slice(end)];
}

/**
 * The commands in a workflow, a shell script or a package script, without what
 * can name a crate or a script without running it: comments (`#` in YAML and
 * shell), the quoted text that echo and printf print, a workflow's `on:` block
 * and its `name:` lines. Continued lines are joined.
 */
function commandText(text, path = null) {
  const yaml = path === null || /\.ya?ml$/.test(path);
  let lines = text.replace(/\\\r?\n[ \t]*/g, " ").split("\n");
  if (path !== "package.json") lines = lines.map((line) => line.replace(/(?:^|\s)#.*$/, ""));
  if (yaml) lines = withoutOn(lines).filter((line) => !/^\s*(?:-\s+)?name:/.test(line));
  return lines
    .join("\n")
    .replace(/\b(echo|printf)((?:\s+-[A-Za-z]+)*)\s+("(?:[^"\\\n]|\\.)*"|'[^'\n]*')/g, '$1$2 ""');
}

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
 * A workflow's job names (its `name:`, else its ID; see jobName); each job's
 * text, after the workflow's own `env:` and `defaults:`, which apply to every
 * job; and the jobs by the plan outputs their `if:` reads:
 * `needs.plan.outputs.run_hmux_checks` is the plan's runHmuxChecks.
 */
export function workflowJobs(yaml) {
  const names = new Set();
  const texts = new Map();
  const byOutput = new Map();
  const lines = yaml.split("\n").map((line) => line.replace(/(?:^|\s)#.*$/, ""));
  const start = lines.findIndex((line) => /^jobs:\s*$/.test(line));
  const shared = start < 0 ? [] : withoutOn(lines.slice(0, start)).filter((line) => !/^name:/.test(line));
  let job = null;
  const finish = () => {
    if (!job) return;
    const name = jobName(job.name ?? job.id);
    names.add(name);
    texts.set(name, [texts.get(name) ?? shared.join("\n"), ...job.lines].join("\n"));
    for (const [, output] of job.condition.join(" ").matchAll(/needs\.plan\.outputs\.(\w+)/g)) {
      const key = output.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
      if (!byOutput.has(key)) byOutput.set(key, new Set());
      byOutput.get(key).add(name);
    }
  };
  for (const line of start < 0 ? [] : lines.slice(start + 1)) {
    if (line.trim() === "") continue;
    if (/^\S/.test(line)) break;
    const id = line.match(/^ {2}([\w-]+):\s*$/);
    if (id) {
      finish();
      job = { id: id[1], name: null, condition: [], inCondition: false, lines: [] };
      continue;
    }
    if (!job) continue;
    job.lines.push(line);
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
  return { names, texts, byOutput };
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
 * The workflows (paths) that a pull request or a merge queue entry starts;
 * the reusable workflows they call are read through `uses:`.
 */
export function startedWorkflows(workflows) {
  return Object.keys(workflows)
    .filter((path) => workflowEvents(workflows[path]).some((event) => PULL_REQUEST_EVENTS.has(event)))
    .sort();
}

/**
 * The cargo commands in a text, each with its manifest (without "./" or a
 * `${{ github.workspace }}/` prefix), its toolchain (`+1.85.0`, or `rustup run
 * 1.85.0 cargo`), its `--target` and its packages.
 */
function cargoCommands(text) {
  return [...text.matchAll(CARGO)].map(([, rustup, toolchain, args]) => ({
    manifest:
      args.match(/--manifest-path[ =]["']?([^\s"']+)/)?.[1].replace(/^(?:\$\{\{[^}]*\}\}\/|\$\{?\w+\}?\/|\$\([^)]*\)\/|\.\/)/, "") ?? null,
    toolchain: toolchain?.trim() ?? (rustup ? `+${rustup}` : null),
    target: args.match(/--target[ =]["']?([^\s"']+)/)?.[1] ?? null,
    packages: [...args.matchAll(/(?:^|\s)(?:-p|--package)[ =]([\w-]+)/g)].map(([, name]) => name),
  }));
}

/**
 * Whether a cargo command is of this kind: the same manifest, and the same
 * toolchain, target and one of the packages where the kind has them. A command
 * that names no package, such as one for the whole workspace, covers them all.
 */
const isCargoOf = (command, kind) =>
  command.manifest === kind.manifest &&
  (kind.toolchain === null || command.toolchain === kind.toolchain) &&
  (kind.target === null || command.target === kind.target) &&
  (kind.packages.length === 0 ||
    command.packages.length === 0 ||
    command.packages.some((name) => kind.packages.includes(name)));

/**
 * The package scripts that these scripts run, themselves included, with the
 * Cargo manifests, the cargo commands that pick a toolchain or a target, and
 * the script files (tests aside) they name.
 */
function reachedFrom(starts, packageScripts) {
  const scripts = new Set();
  const manifests = new Set();
  const commands = [];
  const files = new Set();
  const unread = [...starts];
  while (unread.length > 0) {
    const name = unread.pop();
    if (scripts.has(name) || !Object.hasOwn(packageScripts, name)) continue;
    scripts.add(name);
    const body = commandText(packageScripts[name], "package.json");
    for (const [, next] of body.matchAll(PNPM_SCRIPT)) unread.push(next);
    for (const [, manifest] of body.matchAll(/--manifest-path[ =]([^\s"']+)/g)) manifests.add(manifest);
    for (const command of cargoCommands(body)) {
      if (command.manifest && (command.toolchain || command.target)) commands.push(command);
    }
    for (const [, file] of body.matchAll(SCRIPT_FILE)) if (!isTest(file)) files.add(file);
  }
  return { scripts, manifests, commands, files };
}

/**
 * The scripts `pnpm gate:scope` can list, each with its scope: the scope's
 * own script, and the one it lists instead when a change selects every scope.
 */
function suiteNames(suiteScripts, everyScopeScripts) {
  const names = new Map();
  for (const [scope, script] of Object.entries(suiteScripts)) names.set(script, scope);
  for (const [scope, script] of Object.entries(everyScopeScripts)) if (script) names.set(script, scope);
  return names;
}

/**
 * What only this suite runs, for each suite (`names` maps each to its scope):
 * the package scripts it reaches, the script files they run, the directories of
 * the Cargo manifests they name and their cargo commands for a toolchain or a
 * target, less those that a suite of another scope reaches too. A workflow that
 * names one of them runs (part of) the suite.
 */
export function suiteMarkers(names, packageScripts) {
  const reached = [...names].map(([name, scope]) => ({ name, scope, ...reachedFrom([name], packageScripts) }));
  return new Map(
    reached.map((own) => {
      const others = reached.filter((other) => other.scope !== own.scope);
      const only = (kind) => [...own[kind]].filter((item) => !others.some((other) => other[kind].has(item)));
      const commands = own.commands.filter(
        (kind, at) =>
          own.commands.findIndex((first) => isCargoOf(first, kind) && isCargoOf(kind, first)) === at &&
          !others.some((other) => other.commands.some((command) => isCargoOf(command, kind))),
      );
      return [
        own.name,
        {
          scripts: only("scripts"),
          files: only("files"),
          crates: only("manifests").map((manifest) => manifest.replace(/\/?Cargo\.toml$/, "")),
          commands,
        },
      ];
    }),
  );
}

const namesScript = (text, name) => new RegExp(`(?<![\\w:-])${escape(name)}(?![\\w:-])`).test(text);
const namesFile = (text, path) => new RegExp(`(?<![\\w-])(?:\\./)?${escape(path)}(?![\\w./-])`).test(text);
// A crate's directory, alone or at the start of a path, also after "./", a
// GitHub expression such as `${{ github.workspace }}/`, a variable such as
// `$repo_root/` or a command substitution's `)/`; not a script name
// such as `hmux:test` or a file such as `hmux.md`. A dependency audit reads a
// crate's Cargo.lock without running its suite.
const namesCrate = (text, crate) =>
  new RegExp(`(?:^|[^\\w./-]|\\}/|\\)/|\\$\\w+/)(?:\\./)?${escape(crate)}(?!/Cargo\\.lock)(?![\\w.:-])`, "m").test(text);
const cargoLabel = ({ manifest, toolchain, target }) =>
  `cargo ${toolchain ? `${toolchain} ` : ""}on ${manifest}${target ? ` for ${target}` : ""}`;

/**
 * What a workflow or a job runs, its own commands first: the package scripts
 * it starts, the script files and reusable workflows it names,
 * and what the package scripts, shell scripts and workflows among them run in
 * turn, each with the steps that lead to it.
 */
function runChain(text, { packageScripts, workflows, readFile }) {
  const found = [{ text: commandText(text), via: [] }];
  const seen = new Set();
  for (let at = 0; at < found.length; at += 1) {
    const { text: from, via } = found[at];
    // The text that names a script or a file is what howItRuns matches, so
    // only what is followed needs an entry of its own.
    const add = (step, body, path = "package.json") => {
      if (seen.has(step) || body === null || body === undefined) return;
      seen.add(step);
      found.push({ text: commandText(body, path), via: [...via, step] });
    };
    for (const [, name] of from.matchAll(PNPM_SCRIPT)) {
      if (Object.hasOwn(packageScripts, name)) add(`\`pnpm ${name}\``, packageScripts[name]);
    }
    for (const [, path] of from.matchAll(SCRIPT_FILE)) {
      if (isFollowed(path)) add(path, readFile(path), path);
    }
    for (const [, path] of from.matchAll(CALLED_WORKFLOW)) add(path, workflows[path] ?? readFile(path), path);
  }
  return found;
}

/**
 * How this chain runs part of the suite these markers belong to, or null: one
 * of its commands names one of its scripts, files or crates, or is one of its
 * cargo commands.
 */
function howItRuns(chain, { scripts, files, crates, commands }) {
  for (const { text, via } of chain) {
    const steps = via.length > 0 ? `runs ${via.join(", which runs ")}` : null;
    const named =
      scripts.find((name) => namesScript(text, name)) ??
      files.find((path) => namesFile(text, path)) ??
      crates.find((crate) => namesCrate(text, crate));
    const cargo = cargoCommands(text).find((command) => commands.some((kind) => isCargoOf(command, kind)));
    const what = named ? `names ${named}` : cargo ? `runs ${cargoLabel(cargo)}` : null;
    if (what) return steps ? `${steps}, which ${what}` : what;
  }
  return null;
}

/**
 * What the checks table in `markdown` says that the plan and the workflows
 * contradict, one sentence each. `suiteScripts` maps each scope to its script
 * and `everyScopeScripts` to the one `pnpm gate:scope` lists instead when a
 * change selects every scope (null for none). `plan` holds public-ci.mjs's
 * RUST_JOB_SCOPES, HOSTED_MACOS_JOBS, PARTLY_MACOS_JOBS and LINUX_LINTED_JOBS;
 * `workflows` maps each workflow's path to its text, `publicWorkflow` is the
 * text of the public checks, and `readFile` returns a repository file's text
 * or null.
 */
export function checksTableProblems({
  file,
  markdown,
  suiteScripts,
  everyScopeScripts = {},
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
  const names = suiteNames(suiteScripts, everyScopeScripts);
  const markers = suiteMarkers(names, packageScripts);
  const context = { packageScripts, workflows, readFile };
  const started = startedWorkflows(workflows);

  const publicJobs = workflowJobs(publicWorkflow);
  const jobsOf = (output) => [...(publicJobs.byOutput.get(output) ?? [])];
  const codeJobs = new Set(jobsOf(CODE_CHECKS));
  const keysOfJob = (job) => [...publicJobs.byOutput].filter(([, jobs]) => jobs.has(job)).map(([key]) => key);
  const jobKeysOf = (scope) =>
    Object.keys(plan.rustJobScopes).filter((key) => plan.rustJobScopes[key].includes(scope));
  // Every job that pull requests or the merge queue run, the public checks
  // first, with its text. The plan says where a public job runs. Another
  // workflow's job runs only in the queue when the workflow runs only there;
  // otherwise its own `if:` may still leave it to the queue.
  const jobs = new Map([...publicJobs.texts].map(([name, text]) => [name, { text, where: "public" }]));
  for (const path of started) {
    const where = workflowEvents(workflows[path]).some((event) => ON_THE_PULL_REQUEST.has(event)) ? "either" : "queue";
    for (const [name, text] of workflowJobs(workflows[path]).texts) {
      if (!jobs.has(name)) jobs.set(name, { text, where });
    }
  }
  const known = (job) => (jobs.has(job) ? job : jobName(job));
  const chains = new Map();
  const chainOf = (job) => {
    if (!chains.has(job)) chains.set(job, runChain(jobs.get(job).text, context));
    return chains.get(job);
  };
  const queueOnly = (job) =>
    jobs.get(job).where === "queue" ||
    keysOfJob(job).some((key) => plan.hostedMacosJobs.includes(key) && !plan.partlyMacosJobs.includes(key));
  const partlyMacos = (job) => keysOfJob(job).some((key) => plan.partlyMacosJobs.includes(key));
  // The platforms besides macOS that a partly macOS job's matrix lists for the
  // pull request; Linux and Windows when its text doesn't say.
  const platformsOf = (job) => {
    const os = [...jobs.get(job).text.matchAll(/^\s*-?\s*os:(.*)$/gm)].map(([, value]) => value).join(" ");
    const named = [/ubuntu|linux/i.test(os) && "Linux", /windows/i.test(os) && "Windows"].filter(Boolean);
    return named.length > 0 ? named : ["Linux", "Windows"];
  };
  const onThePullRequest = (job) => jobs.get(job).where === "public" && !queueOnly(job) && !partlyMacos(job);

  for (const script of names.keys()) {
    const rows = table.rows.filter((row) => row.suites.includes(script)).length;
    if (rows !== 1) problems.push(`${file}: the checks table lists \`${script}\` in ${rows} rows instead of one.`);
  }
  for (const key of Object.keys(plan.rustJobScopes).filter((key) => jobsOf(key).length === 0)) {
    problems.push(`${file}: no job of the public checks runs on the plan's ${key}.`);
  }

  // Each suite the table or the paragraph says no job runs, and who says so;
  // the suites whose row names jobs.
  const claims = new Map();
  const withJobs = new Set();
  for (const row of table.rows) {
    const suites = row.suites.filter((suite) => names.has(suite));
    for (const suite of row.suites.filter((suite) => !names.has(suite))) {
      problems.push(`${file}: the checks table lists \`${suite}\`, which is not a suite \`pnpm gate:scope\` lists.`);
    }
    for (const job of row.jobs.filter((job) => !jobs.has(known(job)))) {
      problems.push(`${file}: the checks table names the job ${job}, which no workflow that pull requests run has.`);
    }
    const rowJobs = row.jobs.map(known).filter((job) => jobs.has(job));
    const given = row.jobs.length > 0 ? `the jobs ${row.jobs.join(", ")}` : "no job";
    if (row.suites.length === 0) {
      // The row for a change that selects no suite.
      for (const job of rowJobs.filter((job) => keysOfJob(job).length > 0)) {
        problems.push(`${file}: the checks table gives a change without suites the job ${job}, which runs only on the plan's ${keysOfJob(job).join(", ")}.`);
      }
    }
    // The suites whose jobs differ from the plan's, grouped by those jobs.
    const wrong = new Map();
    for (const suite of suites) {
      const keys = jobKeysOf(names.get(suite));
      if (keys.length > 0) {
        const expected = new Set(keys.flatMap(jobsOf));
        if (keys.some((key) => plan.linuxLintedJobs.includes(key))) {
          for (const job of jobsOf(LINUX_LINTS)) expected.add(job);
        }
        if (!sameSet([...new Set(row.jobs.map(known))], expected)) {
          wrong.set(listed(expected), [...(wrong.get(listed(expected)) ?? []), suite]);
        }
        continue;
      }
      if (rowJobs.length === 0) continue;
      // A suite without a job of the plan: the jobs every code change run it,
      // or a job whose steps run it does, and a job builds its crate.
      const own = markers.get(suite);
      const unproven = rowJobs.filter((job) => !codeJobs.has(job) && !howItRuns(chainOf(job), own));
      const someCode = rowJobs.filter((job) => codeJobs.has(job));
      if (unproven.length > 0) {
        problems.push(`${file}: the checks table gives \`${suite}\` ${given}, but ${listed(unproven)} ${unproven.length === 1 ? "doesn't" : "don't"} run it.`);
      } else if (someCode.length > 0 && someCode.length < codeJobs.size) {
        const what = `only the jobs every code change runs: ${listed(codeJobs)}`;
        wrong.set(what, [...(wrong.get(what) ?? []), suite]);
      } else if (
        own.crates.length + own.commands.length > 0 &&
        !rowJobs.some((job) => howItRuns(chainOf(job), { ...own, scripts: [], files: [] }))
      ) {
        problems.push(`${file}: the checks table gives \`${suite}\` ${given}, but none of them builds ${listed(own.crates.length > 0 ? own.crates : own.commands.map(cargoLabel))}.`);
      }
    }
    for (const [what, wrongSuites] of wrong) {
      problems.push(`${file}: the checks table gives ${quoted(wrongSuites)} ${given}, but ${wrongSuites.length === 1 ? "it selects" : "they select"} ${what}.`);
    }

    // Where the row's jobs run for the pull request.
    const inQueue = rowJobs.filter(queueOnly);
    const partly = rowJobs.filter(partlyMacos);
    const allOnThePullRequest = rowJobs.every(onThePullRequest);
    const whose = suites.length > 0 ? `${quoted(suites)} ${selects(suites)}` : "a change without suites selects";
    const said = problems.length;
    if (inQueue.length + partly.length > 0 && !/merge queue/.test(row.where)) {
      problems.push(`${file}: the checks table doesn't say that the merge queue runs a job that ${whose}.`);
    } else if (rowJobs.length > 0 && allOnThePullRequest && /merge queue/.test(row.where)) {
      problems.push(`${file}: the checks table says that the merge queue runs a job that ${whose}, but none of those jobs needs a hosted macOS runner.`);
    }
    const platforms = [...new Set(partly.flatMap(platformsOf))];
    const unlisted = ["Linux", "Windows"].filter((name) => !platforms.includes(name) && new RegExp(`\\b${name}\\b`).test(row.where));
    if (partly.length > 0 && platforms.some((name) => !row.where.includes(name))) {
      problems.push(`${file}: the checks table doesn't say that a job that ${whose} runs on ${platforms.join(" and ")} for the pull request.`);
    } else if (partly.length > 0 && unlisted.length > 0) {
      problems.push(`${file}: the checks table says that a job that ${whose} runs on ${unlisted.join(" and ")} for the pull request, but none of those jobs does.`);
    } else if (partly.length === 0 && /Linux and Windows/.test(row.where)) {
      problems.push(
        inQueue.length > 0
          ? `${file}: the checks table says that a job that ${whose} runs on Linux and Windows for the pull request, but it runs only on macOS.`
          : `${file}: the checks table says that a job that ${whose} runs on Linux and Windows for the pull request, but none of those jobs leaves a macOS part to the merge queue.`,
      );
    }
    if ((row.jobs.length === 0) !== /^Don't run/.test(row.where)) {
      problems.push(
        row.jobs.length === 0
          ? `${file}: the checks table gives ${quoted(suites)} no job but doesn't say "Don't run".`
          : `${file}: the checks table gives ${quoted(suites)} ${given} but says "Don't run".`,
      );
    }
    if (problems.length === said && rowJobs.length > 0) {
      if (inQueue.length > 0 && /^Runs\b/.test(row.where)) {
        problems.push(`${file}: the checks table says that the pull request runs the jobs that ${whose}, but ${listed(inQueue)} ${inQueue.length === 1 ? "runs" : "run"} only in the merge queue.`);
      } else if (allOnThePullRequest && !/^Runs\b/.test(row.where)) {
        problems.push(`${file}: the checks table doesn't say that the pull request runs the jobs that ${whose}.`);
      }
    }
    if (row.jobs.length === 0) for (const suite of suites) claims.set(suite, "the checks table says no job runs");
    else for (const suite of suites) withJobs.add(suite);
  }
  for (const suite of table.leftOut) {
    if (!names.has(suite)) {
      problems.push(`${file}: the paragraph after the checks table names \`${suite}\`, which is not a suite \`pnpm gate:scope\` lists.`);
    } else if (!claims.has(suite)) {
      claims.set(suite, "the paragraph after the checks table says the jobs leave out");
    }
  }

  const workflowChains = new Map(started.map((path) => [path, runChain(workflows[path], context)]));
  for (const [suite, claim] of claims) {
    // A suite whose row names jobs builds its crate there; the paragraph says
    // they leave out its own scripts, files and cargo commands.
    const own = withJobs.has(suite) ? { ...markers.get(suite), crates: [] } : markers.get(suite);
    if (own.scripts.length + own.files.length + own.crates.length + own.commands.length === 0) {
      problems.push(`${file}: ${claim} \`${suite}\`, but no package script, file or crate is that suite's alone, so the check can't tell.`);
      continue;
    }
    for (const [path, chain] of workflowChains) {
      const how = howItRuns(chain, own);
      if (how) problems.push(`${file}: ${claim} \`${suite}\`, but ${path}, which runs for pull requests, ${how}.`);
    }
  }
  return problems;
}
