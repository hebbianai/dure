import fs from "node:fs";
import path from "node:path";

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

// 사고로 태어나는 배럴 차단(2026-08-17): 한 모듈이 다른 모듈들의 표면을
// 무료 예산(2)을 넘어 재수출하면 dock.ts처럼 사실상의 배럴이 된다 — 소비자
// 수십 곳이 허브 하나에 fan-in 하고, 하위 모듈 수정마다 잠재 영향권이 허브
// 전체로 넓어진다(2026-08-17 dock 탈배럴의 원인). 지정 배럴 둘만 면제:
// invoke 파사드(src/lib/ipc.ts)와 생성 계약 표면
// (src/contracts/terminalStateProtocol.ts). 기록값은 예산을 뺀 초과분이라
// baseline 없이 0-비교로 동작하고, 국소 호환 재노출 1~2개는 자유다.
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

// 컴포넌트의 전역 store 직접 결합 동결(2026-08-17): src/components/ 아래
// 새 파일은 useStore를 직접 읽는 대신 클러스터 훅/셀렉터를 경유한다. 기존
// 73개 파일은 baseline 부채로 등재되어 자유롭게 수정되지만, 목록 밖의 새
// 결합 파일은 이 게이트가 막는다 — 전역 store fan-in(286)이 컴포넌트 재사용
// 성과 테스트 격리를 갉아먹는 것을 파일 단위에서 멈춘다. Removing a
// coupling also removes its allowance (pnpm architecture:ratchet).
function componentStoreCouplingByFile(root) {
  const coupled = {};
  // Value imports only — `import type`은 런타임 결합이 아니다. 테스트는
  // store 시딩이 정당하고, `use*` 배선 훅 파일은 클러스터의 **지정 결합
  // 지점**이다(AGENTS: React 훅은 lib 금지 → store 배선은 components의
  // use* 훅이 소유). 컴포넌트 본체는 그 훅을 소비해 렌더링만 남긴다.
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

// god-file 다이어트 ratchet: 이 줄 수를 넘는 손으로 쓰는 소스 파일은
// baseline에 등재된 기존 부채만 허용된다. push/CI에서는 exact base와도 비교해
// 이번 변경의 순증가를 막는다 — AGENTS.md "만진 부분은 슬라이스로 추출"
// 규칙의 기계적 강제. baseline 감소는 일상 변경과 분리된 명시적 debt
// milestone에서만 한다.
//
// Scope: every root of hand-written JS/TS (#1139). Until 2026-12-01 only src/
// .ts/.tsx was counted, so scripts/, mobile/src and cli/ — and every .mjs
// file — grew past the threshold unseen (cli/dure.mjs 5,189 lines, mobile
// app.ts 4,978). Their debt on that day is the frozen baseline. A new root is
// one entry here; the scan, the ratchet and the base-revision reader
// (architecture-fitness-base.mjs) all read this list.
export const GOD_FILE_ROOTS = ["src", "mobile/src", "scripts", "cli"];
const GOD_FILE_EXTENSIONS = new Set([".ts", ".tsx", ".mjs"]);
const GOD_FILE_TEST = /\.test\.(?:ts|tsx|mjs)$/;
const GOD_FILE_LINE_THRESHOLD = 900;
export const GOD_FILE_RATCHET_MINIMUM_REDUCTION = 25;
const GOD_FILE_EXEMPT = new Set([
  "src/lib/ipc.ts",
  // 변환 스크립트(scripts/themes/convert-schemes.mjs) 산출물 — 손으로 편집하지
  // 않는 데이터라 "쪼개서 줄여라" 라쳇의 대상이 아니다. 스킴 큐레이션이 늘면
  // 900줄을 자연스럽게 넘는다.
  "src/lib/theme/bundledThemes.ts",
]);
const GOD_FILE_EXEMPT_PREFIXES = [
  // src/lib/ipc/ 면제: directTauriInvoke 규칙이 invoke 래퍼를 이 디렉토리로
  // 강제한다 — 여기서 성장까지 막으면 에이전트가 invoke를 컴포넌트에
  // 흩뿌리는 더 나쁜 우회를 하게 된다. 2026-08-01 도메인 분할(1단계)로 구
  // ipc.ts 단일 파일 면제가 디렉토리 면제로 승계됐다. 주의: 이 승계는 invoke
  // 면제와 달리 엄밀한 동일 강도가 아니다 — 래퍼가 아닌 파일을 이 디렉토리에
  // 두면 900줄 라쳇을 피할 수 있다(commandOwnership 테스트는 중복만 잡는다).
  // "디렉토리 내 파일은 invoke 래퍼(또는 그 계약)여야 한다" 규칙 강화가
  // 남은 부채다. (hmux.ts 1069줄은 2026-08-01 contracts 분리로 493+615 해소.)
  "src/lib/ipc/",
  // buf/protoc-gen-es output regenerated from the .proto schema by
  // `pnpm terminal-state-protocol:generate` and checked for drift. It is never
  // edited by hand, so the split-to-shrink ratchet cannot apply.
  "src/contracts/generated/",
  // i18n 사전 — 문자열이 늘 때마다 기계적으로 자라는 데이터 파일이라 "쪼개서
  // 줄여라" 라쳇의 대상이 아니다. 정합성은 데스크톱 i18nCoverage와 모바일
  // catalogCoverage vitest 게이트가 맡는다.
  "src/locales/",
  "mobile/src/locales/",
];

/** True for a repository path the god-file ratchet counts. */
export function isGodFileSource(filename) {
  return (
    GOD_FILE_ROOTS.some((sourceRoot) => filename.startsWith(`${sourceRoot}/`)) &&
    GOD_FILE_EXTENSIONS.has(path.extname(filename)) &&
    !GOD_FILE_TEST.test(filename) &&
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

export function scanArchitecture(root) {
  return {
    flatRootFiles: flatRootFileCounts(root),
    // invoke 래퍼의 유일한 집(2026-08-01 도메인 분할 후 barrel + src/lib/ipc/
    // 디렉토리). 그 밖의 모든 파일은 여전히 직접 invoke가 차단된다 — invoke
    // 면제는 파일→디렉토리로 범위만 옮긴 동일 강도다. (900줄 god-file 면제의
    // 디렉토리 승계는 GOD_FILE_EXEMPT_PREFIXES 주석 참조 — 그쪽은 2단계 부채가 남는다.)
    directTauriInvoke: countByFile(root, DIRECT_INVOKE, (filename) =>
      filename === "src/lib/ipc.ts" || filename.startsWith("src/lib/ipc/"),
    ),
    concreteProviderBranch: countByFile(root, PROVIDER_LITERAL_BRANCH),
    concreteRuntimeBranch: countByFile(root, RUNTIME_LITERAL_BRANCH),
    godFileLines: godFileLinesByFile(root),
    barrelReexportExcess: barrelReexportExcessByFile(root),
    componentStoreCoupling: componentStoreCouplingByFile(root),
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
    allowance: MILESTONE_ALLOWANCE,
    measure: godFileLineCount,
  },
  {
    rule: "flatRootFiles",
    unit: "file(s)",
    advice: "new files belong in existing src/components/ or src/lib/ domain folders",
    allowance: EXACT_ALLOWANCE,
  },
  {
    rule: "componentStoreCoupling",
    unit: "direct @/store import",
    advice: "new components read through cluster hooks/selectors",
    allowance: EXACT_ALLOWANCE,
  },
  {
    rule: "barrelReexportExcess",
    unit: "re-export(s) beyond the free budget of 2",
    advice: "split the module instead of growing a barrel",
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
        `${rule}: ${key} has ${count} ${unit}, baseline allows ${allowances[key] ?? 0}${advice ? ` — ${advice}` : ""}`,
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
    ...versionlessDtoViolations(root),
  ];
}

export function godFileGrowthViolations(current, base) {
  const violations = [];
  // 순수 이동(폴더 재배치) 무해화: base에 같은 경로가 없으면 같은 basename의
  // base 항목을 승계한다 — 경로 키만 보면 이동이 "0에서 성장"으로 오탐돼
  // 재배치 경계를 넘는 모든 push가 막힌다(2026-08-01 lib 재배치에서 실측).
  // basename이 base에 여러 개면 가장 큰 값을 쓴다(성장은 여전히 잡힌다).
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
        `godFileGrowth: ${filename} grew from ${baseCount} to ${count} line(s) in this change — extract the added responsibility instead`,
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
