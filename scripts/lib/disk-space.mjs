/**
 * Decides which build outputs may be reclaimed (GC). A pure module.
 *
 * Background (the 2026-07-30 incident): this repository keeps about 100 linked
 * worktrees at once. Each has its own `target/` per cargo workspace (`hmux/`,
 * `src-tauri/`, `crates/*`, `mobile/src-tauri/`), and one grows to
 * 10-50GiB. Nobody removed them, so the total only grew. It was found with
 * 386MiB left on a 1.8TiB disk, and the symptom was "the build runs for 20
 * minutes, then dies with `No space left on device`", for gates, CI and the
 * dev app alike.
 *
 * That failure is bad in two ways:
 *  1. It fails **late**. Free space is known *before* a build starts, yet
 *     cargo dies only at the link step, and all the CPU and waiting until then
 *     are lost.
 *  2. It **hurts others**. One worktree that fills the disk kills other
 *     agents' gates too, and the worktree that caused it is in none of their
 *     logs.
 *
 * So the decisions live here as pure functions: what may go
 * (eligibility), how much must go (reclaimNeed), what goes first
 * (planReclaim), and whether a path about to be removed really is build output
 * (isBuildOutputPath). They are tested without fs, git or process lookups.
 *
 * Why removing is safe: `target/` is generated output, never committed or
 * edited by hand. What is lost is rebuild time, never state that cannot be
 * recovered.
 */

export const GIB = 1024 ** 3;

/** How much free space admission keeps on the volume, how far a reclaim
 *  frees it, and whether admission may remove other worktrees' landed build
 *  outputs by itself, for each kind of host a build runs on.
 *  `build-storage-host.mjs` decides which kind this host is.
 *
 *  `shared` is a host where many worktrees build at once and opt in. Its floor
 *  rationale is unchanged from 2026-07-30: one `pnpm verify:release` fills
 *  hmux/target and src-tauri/target together, measured at 25-50GiB combined,
 *  so the floor leaves room for one more worst-case full build after the
 *  admitted one. It was 100GiB, sized for a 1.8TiB host; on a 926GB volume
 *  100GiB plus a build budget exceeded the free space the machine ever has and
 *  refused every deploy (2026-09-01). 60GiB still covers a worst-case full
 *  build with margin; do not lower it without a measurement, or concurrent
 *  builds return to dying at the link step. The goal is twice the floor:
 *  reclaim buys headroom for a second build, it does not vacuum every landed
 *  worktree on the host.
 *
 *  `personal` is every other machine: one person builds, usually one build at
 *  a time, and other builds are already counted by their reservations. Its
 *  floor keeps the system usable rather than room for a peer's worst-case
 *  build: 10GiB, and 5GiB for a frontend build, whose vite build and vitest
 *  run write well under 1GiB. Admission there never removes other worktrees'
 *  outputs; a refusal prints the `pnpm disk:gc` command instead.
 *
 *  `disposable` is a GitHub-hosted runner. It shares its volume with no other
 *  build and is discarded after its job, so a build there keeps no floor and
 *  reserves nothing: a `macos-15` VM has about 46 GiB free, on which the
 *  release build uses under 10 GiB.
 *
 *  `nativeBuilds` is how many native builds the host runs at once
 *  (scripts/lib/native-build-slot.mjs). Shared and personal hosts compile one
 *  thing at a time. A disposable runner runs two: the release build's
 *  independent lanes then overlap on its 3 cores (#2866). */
export const BUILD_HOSTS = Object.freeze({
  shared: buildHost({
    floorBytes: 60 * GIB, goalBytes: 120 * GIB, reclaims: true,
  }),
  personal: buildHost({
    floorBytes: 10 * GIB,
    classFloorBytes: { frontend: 5 * GIB },
    goalBytes: 20 * GIB,
    reclaims: false,
  }),
  disposable: buildHost({
    floorBytes: 0, goalBytes: 0, reclaims: false, reserves: false, nativeBuilds: 2,
  }),
});

function buildHost({
  floorBytes, classFloorBytes = {}, goalBytes, reclaims, reserves = true, nativeBuilds = 1,
}) {
  return Object.freeze({
    floorBytes,
    classFloorBytes: Object.freeze(classFloorBytes),
    goalBytes,
    reclaims,
    reserves,
    nativeBuilds,
  });
}

/** The floor a host keeps for one build class, or for a build outside the
 *  classes when `buildClass` is undefined. */
export function buildHostFloorBytes(host, buildClass) {
  return (buildClass !== undefined &&
    Object.hasOwn(host.classFloorBytes, buildClass))
    ? host.classFloorBytes[buildClass]
    : host.floorBytes;
}

/** Aggregate generated `target/` budget across local linked worktrees. This is
 * intentionally generous enough for several warm Rust workspaces while still
 * bounding monotonic growth on the 1.8TiB shared development host. Smaller
 * volumes remain protected by the independent free-space floor. */
export const DEFAULT_LOCAL_CACHE_BUDGET_BYTES = 600 * GIB;

/** One entry per reusable execution class: the worst-case growth admitted
 * for one cooperating build (`budgetBytes`) and the cargo workspaces whose
 * `target/` directories that growth lands in (`cargoWorkspaces`). The budget
 * is deliberately coarse: a caller selects an execution class, while the
 * shared admission authority owns all arithmetic. Adding per-command guesses
 * at call sites would recreate the overbooking bug with several competing
 * truths.
 *
 * `dev` was 50GiB, which no measurement supported: a fully warm dev worktree
 * here holds 13.2GiB in src-tauri/target, and a `dev` build only grows that one
 * workspace. Combined with the floor it made `pnpm app:dev:deploy` demand more
 * free space than this volume has, so the daily driver could never relaunch
 * (2026-09-01). 20GiB is ~1.5x the measured warm footprint. The release-class
 * budgets stay where they are: they cover several workspaces at once and have
 * not been measured down.
 *
 * `cli` was named `rust` and sized 40GiB, as if it gated a whole Rust
 * workspace. Its only caller is the Dure CLI control-plane build, which builds
 * one package out of crates/dure-app; that workspace's target measures 648MB
 * after a cold release build and 835MB in a long-lived worktree. Asking 40GiB
 * for it put the dev-launch prerequisite chain over this volume and failed
 * every deploy even after the `dev` budget was fixed (2026-09-01). 4GiB is ~5x
 * the larger measurement. The name moved with the number: a future
 * whole-workspace Rust gate must add its own class rather than inherit a
 * single-package budget, and `buildStorageClass` fails closed on the old name
 * instead of silently under-booking.
 *
 * `ios-release` is the App Store build of the phone app
 * (`ios-app-store-build.mjs`): one release build for one target. It was asked
 * `mobile`'s 35GiB, which also admits the debug device build and the mobile
 * Rust gate. A fresh build of 0.1.10 left 2.74GiB (2026-12-13): 2.45 in
 * mobile/src-tauri/target, 0.12 in Xcode's DerivedData, 0.11 for the library
 * Xcode links and 0.06 for the archive and the IPA. Free space was not sampled
 * while it ran, so 6GiB leaves a little more than the same again for what it
 * writes and removes in between.
 *
 * `cargoWorkspaces` lists only the workspaces a class is known to build. A
 * rebuild is credited the warm output already in their target directories
 * (`buildStorageRequestBytes`); a workspace missing from the list is never
 * credited, so a stale list errs toward the full budget. */
export const BUILD_STORAGE_CLASSES = Object.freeze({
  frontend: storageClass(10 * GIB, []),
  cli: storageClass(4 * GIB, ["crates/dure-app"]),
  mobile: storageClass(35 * GIB, ["mobile/src-tauri"]),
  "ios-release": storageClass(6 * GIB, ["mobile/src-tauri"]),
  full: storageClass(50 * GIB, ["hmux", "src-tauri", "crates/dure-app"]),
  qa: storageClass(50 * GIB, [
    "hmux", "src-tauri", "crates/dure-app", "mobile/src-tauri",
  ]),
  dev: storageClass(20 * GIB, ["src-tauri"]),
});

function storageClass(budgetBytes, cargoWorkspaces) {
  return Object.freeze({
    budgetBytes,
    cargoWorkspaces: Object.freeze(cargoWorkspaces),
  });
}

export function buildStorageClass(kind) {
  const entry = Object.hasOwn(BUILD_STORAGE_CLASSES, kind)
    ? BUILD_STORAGE_CLASSES[kind]
    : undefined;
  if (!entry) throw new Error(`unknown build storage class: ${String(kind)}`);
  return entry;
}

/** The least a class build requests however warm its targets are. An
 *  incremental rebuild writes new artifacts and incremental state beside the
 *  old ones, and cargo never deletes the old ones itself. Measured here
 *  (2026-12-06): a one-file rebuild grew a warm target by 0.4GiB, and a
 *  rebuild that recompiled every path crate of src-tauri or crates/dure-app
 *  grew it by 2.7-3.3GiB; 8GiB keeps more than twice the larger. */
export const MIN_BUILD_STORAGE_REQUEST_BYTES = 8 * GIB;

/** What a class build can still add to the volume: its budget minus the warm
 *  output already in its own target directories, never below the minimum. A
 *  budget smaller than the minimum is requested whole. */
export function buildStorageRequestBytes({ budgetBytes, warmBytes = 0 }) {
  const warm = Number.isSafeInteger(warmBytes) && warmBytes > 0 ? warmBytes : 0;
  return Math.max(
    Math.min(budgetBytes, MIN_BUILD_STORAGE_REQUEST_BYTES),
    budgetBytes - warm,
  );
}

/**
 * POSIX `df -k <path>` 출력에서 사용 가능한 바이트를 읽는다.
 *
 * macOS와 Linux의 컬럼 수가 다르고(macOS는 iused/ifree/%iused가 더 붙는다),
 * 장치 이름이 길면 Linux df는 데이터 행을 줄바꿈한다. 그래서 헤더에서
 * "Avail"로 시작하는 컬럼의 위치를 찾아 쓰고, 그 위치가 숫자가 아니면
 * 두 형식이 공통으로 갖는 4번째 컬럼(fs, blocks, used, avail)로 되돌린다.
 *
 * @returns {number|null} 바이트. 파싱 실패면 null (호출자는 게이트를 막지 않는다)
 */
export function parseDfAvailableBytes(stdout) {
  const lines = String(stdout ?? "")
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);
  if (lines.length < 2) return null;

  const header = lines[0].split(/\s+/);
  const availIndex = header.findIndex((column) => /^avail/i.test(column));

  // 장치 이름이 길어 데이터 행이 줄바꿈된 경우: 숫자만 있는 다음 행과 이어 붙인다.
  const rows = lines.slice(1);
  const joined = [];
  for (const row of rows) {
    const fields = row.split(/\s+/);
    if (joined.length > 0 && fields.length > 0 && /^\d/.test(fields[0]) === false) {
      joined.push(fields);
      continue;
    }
    if (fields.length < 4 && joined.length > 0) {
      joined[joined.length - 1] = joined[joined.length - 1].concat(fields);
      continue;
    }
    joined.push(fields);
  }
  const data = joined[0] ?? [];
  const wrapped = data.length < 4 && joined.length > 1 ? data.concat(joined[1]) : data;

  const candidates = [availIndex, 3, wrapped.length >= 4 ? wrapped.length - 3 : -1];
  for (const index of candidates) {
    if (index < 0 || index >= wrapped.length) continue;
    const raw = wrapped[index];
    if (!/^\d+$/.test(raw)) continue;
    return Number(raw) * 1024;
  }
  return null;
}

/**
 * 얼마나 회수해야 하는지.
 *
 * @param {{availBytes: number|null, floorBytes?: number, goalBytes?: number}} input
 * @returns {{belowFloor: boolean, needBytes: number, unknown: boolean}}
 */
export function reclaimNeed({
  availBytes,
  floorBytes = BUILD_HOSTS.shared.floorBytes,
  goalBytes = BUILD_HOSTS.shared.goalBytes,
}) {
  // 공간을 못 읽었으면 아무 주장도 하지 않는다 — 측정 실패로 빌드를 막으면
  // 디스크가 멀쩡한 머신에서 게이트가 통째로 멈춘다(fail-open).
  if (typeof availBytes !== "number" || !Number.isFinite(availBytes)) {
    return { belowFloor: false, needBytes: 0, unknown: true };
  }
  const goal = Math.max(goalBytes, floorBytes);
  return {
    belowFloor: availBytes < floorBytes,
    needBytes: Math.max(0, goal - availBytes),
    unknown: false,
  };
}

export function storageReclaimNeed({
  availBytes,
  totalCacheBytes,
  floorBytes = BUILD_HOSTS.shared.floorBytes,
  goalBytes = BUILD_HOSTS.shared.goalBytes,
  cacheBudgetBytes = DEFAULT_LOCAL_CACHE_BUDGET_BYTES,
}) {
  const freeSpace = reclaimNeed({ availBytes, floorBytes, goalBytes });
  const cacheExcessBytes = Number.isFinite(totalCacheBytes)
    ? Math.max(0, totalCacheBytes - cacheBudgetBytes)
    : 0;
  return {
    ...freeSpace,
    cacheExcessBytes,
    freeSpaceNeedBytes: freeSpace.needBytes,
    needBytes: Math.max(freeSpace.needBytes, cacheExcessBytes),
    overCacheBudget: cacheExcessBytes > 0,
  };
}

/**
 * 한 워크트리의 빌드 산출물을 지워도 되는지 — 순수 판정.
 *
 * 두 단계(tier)를 둔다:
 *  - `safe`: 랜딩 완료 + clean + 그 워크트리를 cwd로 잡은 프로세스 없음.
 *    아무의 작업도 방해하지 않는다 — 자동 GC는 이것만 쓴다.
 *  - `aggressive`: an operator may override only Git-state heuristics
 *    (unlanded or dirty) for an otherwise idle worktree.
 *
 * Neither tier ever overrides a Dure session reference, live activity, an
 * active build, the caller's worktree, or explicit protection. Process-CWD
 * absence is authority only for disposable build outputs; it must never
 * authorize removing the worktree.
 */
export function buildOutputEligibility({
  isCurrentWorktree = false,
  isProtected = false,
  isSessionReferenced = false,
  hasLiveBuild = false,
  landed = false,
  dirty = false,
  hasLiveProcess = false,
  aggressive = false,
}) {
  if (hasLiveBuild) return { eligible: false, reason: "building" };
  if (isCurrentWorktree) return { eligible: false, reason: "current-worktree" };
  if (isProtected) return { eligible: false, reason: "protected" };
  if (isSessionReferenced) {
    return { eligible: false, reason: "session-referenced" };
  }
  if (hasLiveProcess) return { eligible: false, reason: "live-process" };
  if (landed && !dirty) {
    return { eligible: true, reason: "landed-clean-idle", tier: "safe" };
  }
  if (!aggressive) {
    if (!landed) return { eligible: false, reason: "unlanded" };
    if (dirty) return { eligible: false, reason: "dirty" };
    return { eligible: false, reason: "live-process" };
  }
  return { eligible: true, reason: "aggressive", tier: "aggressive" };
}

/**
 * Continue a transaction that already isolated one exact generated output.
 * Git and age heuristics cannot revoke that durable claim; session references,
 * processes, the current worktree, and explicit protection remain authoritative
 * until deletion.
 */
export function isolatedBuildOutputEligibility({
  isCurrentWorktree = false,
  isProtected = false,
  isSessionReferenced = false,
  hasLiveBuild = false,
  hasLiveProcess = false,
}) {
  if (hasLiveBuild) return { eligible: false, reason: "building" };
  if (isCurrentWorktree) return { eligible: false, reason: "current-worktree" };
  if (isProtected) return { eligible: false, reason: "protected" };
  if (isSessionReferenced) {
    return { eligible: false, reason: "session-referenced" };
  }
  if (hasLiveProcess) return { eligible: false, reason: "live-process" };
  return {
    eligible: true,
    reason: "isolated-transaction",
    tier: "recovery",
  };
}

/**
 * 필요량을 채울 만큼만 고른다 — 큰 것부터.
 *
 * 필요량만큼만 지우는 이유: 디스크를 비우는 값은 남의 재빌드 시간이다. 목표를
 * 넘겨 더 지우면 그만큼을 공짜로 태운다. `needBytes`가 null/Infinity면 전량.
 *
 * @param {{path: string, bytes: number}[]} candidates
 * @param {number|null} needBytes
 */
export function planReclaim(candidates, needBytes) {
  const all = needBytes === null || needBytes === Infinity;
  // 같은 크기끼리는 경로 순 — 같은 입력이 같은 계획을 내야 진단이 재현된다.
  const ordered = [...candidates].sort(
    (a, b) => b.bytes - a.bytes || a.path.localeCompare(b.path),
  );
  const selected = [];
  let freedBytes = 0;
  for (const candidate of ordered) {
    if (!all && freedBytes >= needBytes) break;
    selected.push(candidate);
    freedBytes += candidate.bytes;
  }
  return {
    selected,
    freedBytes,
    satisfied: all ? true : freedBytes >= (needBytes ?? 0),
  };
}

/**
 * 지우기 직전 마지막 방어선.
 *
 * 경로 조작이나 계산 실수로 워크트리 루트나 소스 디렉터리가 넘어오는 경우를
 * 막는다. 통과 조건: 저장소 루트 아래이고, 마지막 요소가 정확히 `target`이며,
 * 다른 `target/` 안에 중첩되지 않았고, `..`가 없다.
 */
export function isBuildOutputPath(repoRoot, path) {
  if (typeof repoRoot !== "string" || typeof path !== "string") return false;
  if (!repoRoot || !path) return false;
  const root = repoRoot.replace(/\/+$/, "");
  if (!path.startsWith(`${root}/`)) return false;
  const relative = path.slice(root.length + 1);
  const segments = relative.split("/");
  if (segments.includes("..") || segments.includes("")) return false;
  if (segments[segments.length - 1] !== "target") return false;
  // 중첩 target (예: hmux/target/debug/target) 은 상위 하나만 지우면 되고,
  // 이런 경로가 넘어왔다는 것 자체가 탐색이 잘못됐다는 신호다.
  if (segments.slice(0, -1).includes("target")) return false;
  return true;
}

/** 사람이 읽는 크기. 로그에만 쓴다. */
export function formatBytes(bytes) {
  if (typeof bytes !== "number" || !Number.isFinite(bytes)) return "?";
  if (bytes >= GIB) return `${(bytes / GIB).toFixed(1)} GiB`;
  return `${Math.round(bytes / (1024 * 1024))} MiB`;
}
