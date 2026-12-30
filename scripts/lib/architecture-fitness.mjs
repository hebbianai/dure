import fs from "node:fs";
import path from "node:path";
import { LIBRARY_PARTS, omittedSources } from "./control-plane-tests.mjs";
import { koreanTestTitles } from "./hangul-output.mjs";

const SOURCE_EXTENSIONS = new Set([".ts", ".tsx"]);

function walk(directory) {
  if (!fs.existsSync(directory)) return [];
  return fs.readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const pathname = path.join(directory, entry.name);
    return entry.isDirectory() ? walk(pathname) : [pathname];
  });
}

function relative(root, pathname) {
  return path.relative(root, pathname).split(path.sep).join("/");
}

function countMatches(source, expressions) {
  return expressions.reduce((total, expression) => {
    const matches = source.match(expression);
    return total + (matches?.length ?? 0);
  }, 0);
}

function countByFile(root, expressions, isExcluded = () => false) {
  const counts = {};
  for (const pathname of walk(path.join(root, "src")).sort()) {
    if (!SOURCE_EXTENSIONS.has(path.extname(pathname))) continue;
    const filename = relative(root, pathname);
    if (isExcluded(filename) || filename.endsWith(".test.ts")) continue;
    const count = countMatches(fs.readFileSync(pathname, "utf8"), expressions);
    if (count > 0) counts[filename] = count;
  }
  return counts;
}

const DIRECT_INVOKE = [
  /\binvoke\s*(?:<[^;\n()]*>)?\s*\(/g,
];

const PROVIDER_LITERAL_BRANCH = [
  /\b(?:[A-Za-z_$][\w$]*)?[Pp]rovider\s*(?:===|!==|==|!=)\s*["'`][a-z][a-z0-9_-]*["'`]/g,
  /["'`][a-z][a-z0-9_-]*["'`]\s*(?:===|!==|==|!=)\s*(?:[A-Za-z_$][\w$]*)?[Pp]rovider\b/g,
  /\bswitch\s*\(\s*(?:[A-Za-z_$][\w$]*)?[Pp]rovider\s*\)/g,
];

const RUNTIME_LITERAL_BRANCH = [
  /\b(?:[A-Za-z_$][\w$]*)?(?:sessionKind|runtimeKind)\s*(?:===|!==|==|!=)\s*["'`][a-z][a-z0-9_-]*["'`]/g,
  /["'`][a-z][a-z0-9_-]*["'`]\s*(?:===|!==|==|!=)\s*(?:[A-Za-z_$][\w$]*)?(?:sessionKind|runtimeKind)\b/g,
  /\bswitch\s*\(\s*(?:[A-Za-z_$][\w$]*)?(?:sessionKind|runtimeKind)\s*\)/g,
];

// Accidental barrels are blocked (2026-08-17). A module that re-exports other
// modules' surfaces beyond the free budget of 2 becomes a barrel in practice,
// as dock.ts did: dozens of consumers fan in to one hub, and every change to a
// module behind it widens the possible impact to the whole hub (why dock.ts
// stopped being a barrel on 2026-08-17). Only two designated barrels are
// exempt: the invoke facade (src/lib/ipc.ts) and the generated contract
// surface (src/contracts/terminalStateProtocol.ts). The recorded value is the
// excess over the budget, so the rule compares with 0 without a baseline, and
// one or two local compatibility re-exports stay free.
const BARREL_REEXPORT = [
  /export\s+(?:type\s+)?\{[^}]*\}\s+from\s+["']/gs,
  /export\s+\*\s+from\s+["']/g,
];
const BARREL_FREE_BUDGET = 2;
const DESIGNATED_BARRELS = new Set([
  "src/lib/ipc.ts",
  "src/contracts/terminalStateProtocol.ts",
]);

function barrelReexportExcessByFile(root) {
  const excess = {};
  const counts = countByFile(root, BARREL_REEXPORT, (filename) =>
    DESIGNATED_BARRELS.has(filename),
  );
  for (const [filename, count] of Object.entries(counts)) {
    if (count > BARREL_FREE_BUDGET) {
      excess[filename] = count - BARREL_FREE_BUDGET;
    }
  }
  return excess;
}

// Components' direct coupling to the global store is frozen (2026-08-17). A new
// file under src/components/ reads state through a cluster hook or selector
// instead of importing the store. The 73 files coupled then are baseline debt
// and may change freely, but this gate stops a new coupled file outside the
// list: the store's fan-in (286 then) erodes component reuse and test
// isolation, and this stops it file by file. Removing a coupling also removes
// its allowance (pnpm architecture:ratchet).
function componentStoreCouplingByFile(root) {
  const coupled = {};
  // Value imports only: `import type` is no runtime coupling. Tests may seed
  // the store, and a `use*` hook file is the cluster's designated coupling
  // point (React hooks stay out of src/lib, so a use* hook under components/
  // owns the store wiring). The component itself consumes that hook and only
  // renders.
  const VALUE_IMPORT = [/import\s+(?!type\s)[^;]*?from\s+["']@\/store["']/gs];
  for (const [filename] of Object.entries(
    countByFile(root, VALUE_IMPORT, (filename) =>
      !filename.startsWith("src/components/") ||
      /\.test\.tsx?$/.test(filename) ||
      /\/use[A-Z][A-Za-z0-9]*\.tsx?$/.test(filename),
    ),
  )) {
    coupled[filename] = 1;
  }
  return coupled;
}

// God-file ratchet: a hand-written source file over this many lines is allowed
// only as debt listed in the baseline. CI, and a local run, also compare it
// with the base of the change (architecture-fitness-base.mjs) and reject any
// net growth, so a change extracts what it adds instead of growing a large
// file. The baseline drops only in an explicit debt milestone, apart from
// everyday changes.
//
// Scope: every root of hand-written JS/TS (#1139). Until 2026-12-01 only src/
// .ts/.tsx was counted, so scripts/, mobile/src and cli/ — and every .mjs
// file — grew past the threshold unseen (cli/dure.mjs 5,189 lines, mobile
// app.ts 4,978). Their debt on that day is the frozen baseline. A new root is
// one entry here; the scan, the ratchet and the base-revision reader
// (architecture-fitness-base.mjs) all read this list.
export const GOD_FILE_ROOTS = ["src", "mobile/src", "scripts", "cli"];
const GOD_FILE_EXTENSIONS = new Set([".ts", ".tsx", ".mjs"]);
const TEST_SOURCE = /\.test\.(?:ts|tsx|mjs)$/;
const GOD_FILE_LINE_THRESHOLD = 900;
export const GOD_FILE_RATCHET_MINIMUM_REDUCTION = 25;
// Where the code a god file may not gain usually belongs, by file; any other
// file gets the general advice. The advice also says how lines are counted
// and links the contributing guide's section on this gate.
const GOD_FILE_MOVE_HINTS = Object.freeze({
  "cli/dure.mjs":
    "move the command into its own cli/lib/<name>-command.mjs module, as cli/lib/send-command.mjs is",
  "mobile/src/app.ts":
    "move the view or flow into its own mobile/src/<name>.ts module, as mobile/src/censusView.ts is",
});
const GOD_FILE_MOVE_DEFAULT =
  "move the added responsibility into its own module beside its callers";
const GOD_FILE_COUNTING =
  "the count is one more than wc -l; see CONTRIBUTING.md#architecture-fitness";

function godFileAdvice(filename) {
  return `${GOD_FILE_MOVE_HINTS[filename] ?? GOD_FILE_MOVE_DEFAULT} (${GOD_FILE_COUNTING})`;
}

const GOD_FILE_EXEMPT = new Set([
  "src/lib/ipc.ts",
  // Output of scripts/themes/convert-schemes.mjs: data nobody edits by hand, so
  // the split-to-shrink ratchet does not apply. It grows past 900 lines as the
  // curated schemes grow.
  "src/lib/theme/bundledThemes.ts",
]);
const GOD_FILE_EXEMPT_PREFIXES = [
  // src/lib/ipc/ is exempt: the directTauriInvoke rule puts every invoke
  // wrapper in this directory, and also stopping its growth would push the
  // worse workaround of scattering invoke across components. The 2026-08-01
  // domain split carried the old single-file exemption of ipc.ts over to the
  // directory. Unlike the invoke exemption, this is not the same strength: a
  // file that is not a wrapper escapes the 900-line ratchet here (the
  // commandOwnership test catches only duplicates). Requiring every file in the
  // directory to be an invoke wrapper or its contract is the remaining debt.
  // (hmux.ts, 1069 lines, was split into 493 + 615 with its contracts on
  // 2026-08-01.)
  "src/lib/ipc/",
  // buf/protoc-gen-es output regenerated from the .proto schema by
  // `pnpm terminal-state-protocol:generate` and checked for drift. It is never
  // edited by hand, so the split-to-shrink ratchet cannot apply.
  "src/contracts/generated/",
  // Translation catalogs: data that grows with every string, so the
  // split-to-shrink ratchet does not apply. The desktop i18nCoverage and the
  // mobile catalogCoverage tests keep them consistent.
  "src/locales/",
  "mobile/src/locales/",
];

/** True for a repository path the god-file ratchet counts. */
export function isGodFileSource(filename) {
  return (
    GOD_FILE_ROOTS.some((sourceRoot) => filename.startsWith(`${sourceRoot}/`)) &&
    GOD_FILE_EXTENSIONS.has(path.extname(filename)) &&
    !TEST_SOURCE.test(filename) &&
    !GOD_FILE_EXEMPT.has(filename) &&
    !GOD_FILE_EXEMPT_PREFIXES.some((prefix) => filename.startsWith(prefix))
  );
}

function lineCount(pathname) {
  return fs.readFileSync(pathname, "utf8").split(/\r?\n/).length;
}

function godFileLinesByFile(root) {
  const counts = {};
  for (const sourceRoot of GOD_FILE_ROOTS) {
    for (const pathname of walk(path.join(root, sourceRoot)).sort()) {
      const filename = relative(root, pathname);
      if (!isGodFileSource(filename)) continue;
      const lines = lineCount(pathname);
      if (lines > GOD_FILE_LINE_THRESHOLD) counts[filename] = lines;
    }
  }
  return counts;
}

function godFileLineCount(root, filename) {
  const pathname = path.resolve(root, filename);
  const isCounted =
    relative(root, pathname) === filename && isGodFileSource(filename);
  if (!isCounted || !fs.existsSync(pathname)) return 0;
  return lineCount(pathname);
}

// Root-level source files may only shrink relative to the frozen baseline.
// New code belongs beside its domain consumers, under the existing clusters.
const FLAT_ROOT_DIRS = ["src/components", "src/lib"];

function flatRootFileCounts(root) {
  const counts = {};
  for (const dir of FLAT_ROOT_DIRS) {
    const full = path.join(root, dir);
    if (!fs.existsSync(full)) continue;
    let count = 0;
    for (const entry of fs.readdirSync(full, { withFileTypes: true })) {
      if (!entry.isFile()) continue;
      if (!SOURCE_EXTENSIONS.has(path.extname(entry.name))) continue;
      if (/\.test\.tsx?$/.test(entry.name)) continue;
      count += 1;
    }
    if (count > 0) counts[dir] = count;
  }
  return counts;
}

// Korean test titles are frozen (2026-12-15, #1915). Contributors read the
// code in English, so a new test title is English. Each file's Korean titles on
// that day are baseline debt: they may stay, but a file may not gain one, and a
// file that had none may not start. Translating titles lowers the count, and
// pnpm architecture:ratchet drops the allowance. scripts/ and cli/ allow none
// at all (scripts/lib/hangul-output.test.mjs), so only these trees are counted.
// What counts as a test title is decided in scripts/lib/hangul-output.mjs.
const KOREAN_TEST_TITLE_ROOTS = ["src", "mobile/src"];

function koreanTestTitlesByFile(root) {
  const counts = {};
  for (const sourceRoot of KOREAN_TEST_TITLE_ROOTS) {
    for (const pathname of walk(path.join(root, sourceRoot)).sort()) {
      const filename = relative(root, pathname);
      if (!TEST_SOURCE.test(filename)) continue;
      const titles = koreanTestTitles(fs.readFileSync(pathname, "utf8"), filename);
      if (titles.length > 0) counts[filename] = titles.length;
    }
  }
  return counts;
}

export function scanArchitecture(root) {
  return {
    flatRootFiles: flatRootFileCounts(root),
    // The only home of invoke wrappers: the barrel and, since the 2026-08-01
    // domain split, the src/lib/ipc/ directory. Every other file still may not
    // call invoke directly; the exemption moved from a file to a directory at
    // the same strength. (The god-file exemption that moved with it is weaker;
    // see GOD_FILE_EXEMPT_PREFIXES.)
    directTauriInvoke: countByFile(root, DIRECT_INVOKE, (filename) =>
      filename === "src/lib/ipc.ts" || filename.startsWith("src/lib/ipc/"),
    ),
    concreteProviderBranch: countByFile(root, PROVIDER_LITERAL_BRANCH),
    concreteRuntimeBranch: countByFile(root, RUNTIME_LITERAL_BRANCH),
    godFileLines: godFileLinesByFile(root),
    barrelReexportExcess: barrelReexportExcessByFile(root),
    componentStoreCoupling: componentStoreCouplingByFile(root),
    koreanTestTitles: koreanTestTitlesByFile(root),
  };
}

// How a baseline section's allowances follow the code they describe.
//
// Exact: an allowance equals the current count. Removing debt must remove its
// allowance in the same change, so the freed headroom cannot hide the next
// regression. `ratchetTo` returns the allowance to keep (null removes the key)
// and never raises one.
const EXACT_ALLOWANCE = Object.freeze({
  isStale: (allowed, count) => allowed > count,
  ratchetTo: (allowed, count) => {
    if (count >= allowed) return allowed;
    return count > 0 ? count : null;
  },
});
// Milestone: god-file allowances drop only when `pnpm architecture:ratchet`
// runs, and only by a meaningful step, so shrinking a god file never forces a
// baseline edit. CI's growth check against the change base stops net growth
// meanwhile. An allowance is stale once its key names no file the gate counts.
const MILESTONE_ALLOWANCE = Object.freeze({
  isStale: (allowed, count) => count === 0,
  ratchetTo: (allowed, count) => {
    if (count > 0 && allowed - count < GOD_FILE_RATCHET_MINIMUM_REDUCTION) {
      return allowed;
    }
    return count > GOD_FILE_LINE_THRESHOLD ? count : null;
  },
});

// Every section of scripts/architecture-fitness-baseline.json, in file order.
// `measure` reads the current count behind one baseline key; god files are
// re-read because the scan records only files over the threshold.
const BASELINE_SECTIONS = Object.freeze([
  { rule: "directTauriInvoke", unit: "site(s)", allowance: EXACT_ALLOWANCE },
  { rule: "concreteProviderBranch", unit: "site(s)", allowance: EXACT_ALLOWANCE },
  { rule: "concreteRuntimeBranch", unit: "site(s)", allowance: EXACT_ALLOWANCE },
  {
    rule: "godFileLines",
    unit: "line(s)",
    advice: godFileAdvice,
    allowance: MILESTONE_ALLOWANCE,
    measure: godFileLineCount,
  },
  {
    rule: "flatRootFiles",
    unit: "file(s)",
    advice: () => "new files belong in existing src/components/ or src/lib/ domain folders",
    allowance: EXACT_ALLOWANCE,
  },
  {
    rule: "componentStoreCoupling",
    unit: "direct @/store import",
    advice: () => "new components read through cluster hooks/selectors",
    allowance: EXACT_ALLOWANCE,
  },
  {
    rule: "barrelReexportExcess",
    unit: "re-export(s) beyond the free budget of 2",
    advice: () => "split the module instead of growing a barrel",
    allowance: EXACT_ALLOWANCE,
  },
  {
    rule: "koreanTestTitles",
    unit: "Korean test title(s)",
    advice: () =>
      "write the new test title in English; a listed test file that moves or splits takes its baseline entry along (see Architecture fitness in CONTRIBUTING.md)",
    allowance: EXACT_ALLOWANCE,
  },
]);
const BASELINE_KEYS = new Set([
  "schemaVersion",
  ...BASELINE_SECTIONS.map(({ rule }) => rule),
]);

function sortedEntries(record) {
  return Object.entries(record ?? {}).sort(([left], [right]) =>
    left.localeCompare(right),
  );
}

function measured(section, root, current, key) {
  return section.measure
    ? section.measure(root, key)
    : (current[section.rule]?.[key] ?? 0);
}

function sectionViolations(section, root, baseline, current) {
  const { rule, unit, advice, allowance } = section;
  const allowances = baseline[rule] ?? {};
  const grown = Object.entries(current[rule] ?? {})
    .filter(([key, count]) => count > (allowances[key] ?? 0))
    .map(
      ([key, count]) =>
        `${rule}: ${key} has ${count} ${unit}, baseline allows ${allowances[key] ?? 0}${advice ? ` — ${advice(key)}` : ""}`,
    );
  const stale = sortedEntries(allowances).flatMap(([key, allowed]) => {
    const count = measured(section, root, current, key);
    return allowance.isStale(allowed, count)
      ? [
          `${rule}: baseline allows ${allowed} ${unit} in ${key}, which now has ${count} — run pnpm architecture:ratchet to lower the stale allowance`,
        ]
      : [];
  });
  return [...grown, ...stale];
}

// One compiler holds the product and one part of its tests (#3323).
// Count the larger build, including ignored tests, without compiling.
function controlPlaneSourceViolations(root) {
  const source = path.resolve(root, "crates/dure-app/control-plane/src");
  const limit = 18 * 1024 * 1024;
  const omitted = omittedSources(source);
  const files = new Set([...walk(source), ...omitted.keys()]);
  const builds = LIBRARY_PARTS.map((part) => ({ part, total: 0, sizes: new Map() }));
  for (const pathname of files) {
    const file = relative(source, pathname);
    if (!file.endsWith(".rs") || file === "main.rs" || file.startsWith("bin/")) continue;
    // Count foo.rs and foo/ together.
    const group = file.split("/", 1)[0].replace(/\.rs$/, "");
    const bytes = fs.statSync(pathname).size;
    for (const build of builds) {
      if (omitted.get(pathname) === build.part) continue;
      build.sizes.set(group, (build.sizes.get(group) ?? 0) + bytes);
      build.total += bytes;
    }
  }
  const [{ total, sizes, part }] = builds.sort((a, b) => b.total - a.total);
  if (total <= limit) return [];
  const largest = [...sizes]
    .sort(([a, left], [b, right]) => right - left || a.localeCompare(b))
    .slice(0, 5)
    .map(([part, bytes]) => `${part} (${bytes})`)
    .join(", ");
  return [
    `The control plane library and its test-${part} tests have ${total} bytes of Rust source, over the ${limit}-byte budget. `
    + `The largest parts by byte count are ${largest} (#3323).`,
  ];
}

function versionlessDtoViolations(root) {
  const violations = [];
  const dtoRoots = [
    "crates/dure-app/src",
    "crates/dure-app/protocol/src",
  ];
  for (const pathname of dtoRoots.flatMap((dtoRoot) => walk(path.join(root, dtoRoot)))
    .filter((candidate) => candidate.endsWith(".rs"))
    .sort()) {
    const filename = relative(root, pathname);
    const lines = fs.readFileSync(pathname, "utf8").split(/\r?\n/);
    let derive = "";
    let collectingDerive = false;
    let serializable = false;
    for (let index = 0; index < lines.length; index += 1) {
      const trimmed = lines[index].trim();
      if (trimmed.startsWith("#[derive(")) {
        collectingDerive = true;
        derive = trimmed;
      } else if (collectingDerive) {
        derive += trimmed;
      }
      if (collectingDerive && trimmed.endsWith(")]")) {
        collectingDerive = false;
        serializable = /\bSerialize\b/.test(derive);
        continue;
      }
      if (collectingDerive || !serializable) continue;
      if (trimmed.startsWith("#[") || trimmed.startsWith("///") || trimmed === "") {
        continue;
      }
      const item = trimmed.match(/^pub\s+(?:struct|enum)\s+([A-Za-z0-9_]+)/);
      if (item && !/V[1-9][0-9]*$/.test(item[1])) {
        violations.push(
          `versionedExtensionDto: ${filename}:${index + 1} ${item[1]} must carry a V<number> suffix`,
        );
      }
      serializable = false;
      derive = "";
    }
  }
  return violations;
}

export function evaluateArchitectureFitness(
  root,
  baseline,
  current = scanArchitecture(root),
) {
  if (baseline.schemaVersion !== 1) {
    return [`baseline: unsupported schemaVersion ${baseline.schemaVersion}`];
  }
  return [
    ...Object.keys(baseline)
      .filter((key) => !BASELINE_KEYS.has(key))
      .map((key) => `baseline: unknown section ${key}`),
    ...BASELINE_SECTIONS.flatMap((section) =>
      sectionViolations(section, root, baseline, current),
    ),
    ...controlPlaneSourceViolations(root),
    ...versionlessDtoViolations(root),
  ];
}

export function godFileGrowthViolations(current, base) {
  const violations = [];
  // A pure move to another folder is no growth: when the base has no file at the
  // same path, the base entry with the same basename carries over. Keyed by
  // path alone, a move reads as growth from 0 and blocks every change across a
  // relocation (seen in the 2026-08-01 src/lib relocation). When several base
  // files share the basename, the largest count applies, so growth is still
  // caught.
  const baseByBasename = new Map();
  for (const [filename, count] of Object.entries(base ?? {})) {
    const name = filename.split("/").pop();
    const prior = baseByBasename.get(name);
    if (prior === undefined || count > prior) baseByBasename.set(name, count);
  }
  for (const [filename, count] of Object.entries(current ?? {})) {
    let baseCount = base?.[filename];
    if (baseCount === undefined) {
      baseCount = baseByBasename.get(filename.split("/").pop()) ?? 0;
    }
    if (count > baseCount) {
      violations.push(
        `godFileGrowth: ${filename} grew from ${baseCount} to ${count} line(s) in this change — ${godFileAdvice(filename)}`,
      );
    }
  }
  return violations;
}

export function planArchitectureRatchet(root, baseline) {
  if (baseline.schemaVersion !== 1) {
    throw new Error(
      `unsupported architecture baseline schemaVersion ${baseline.schemaVersion}`,
    );
  }

  const nextBaseline = JSON.parse(JSON.stringify(baseline));
  const changes = [];
  const current = scanArchitecture(root);
  for (const section of BASELINE_SECTIONS) {
    const { rule, allowance } = section;
    for (const [filename, allowed] of sortedEntries(baseline[rule])) {
      const count = measured(section, root, current, filename);
      const nextAllowed = allowance.ratchetTo(allowed, count);
      if (nextAllowed === allowed) continue;

      if (nextAllowed === null) {
        delete nextBaseline[rule][filename];
      } else {
        nextBaseline[rule][filename] = nextAllowed;
      }
      changes.push({ rule, filename, previousAllowed: allowed, nextAllowed, count });
    }
  }
  return { baseline: nextBaseline, changes };
}

export function readArchitectureBaseline(root) {
  return JSON.parse(
    fs.readFileSync(
      path.join(root, "scripts/architecture-fitness-baseline.json"),
      "utf8",
    ),
  );
}
