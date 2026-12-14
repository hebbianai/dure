import { execFileSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import { runWithBuildStorage } from "../run-with-build-storage.mjs";
import { assertHeadroom, ensureHeadroom } from "./build-storage-admission.mjs";
import {
  BUILD_STORAGE_RESERVATION_ENV,
  inspectBuildStorageReservations,
} from "./build-storage-reservation.mjs";
import { buildStorageClass, GIB } from "./disk-space.mjs";
import { withoutLocalGitOverrides } from "./git-environment.mjs";
import { observeWarmBuildOutput } from "./warm-build-output.mjs";

/** Every fixture lease owner reads as a live process. */
const observeProcesses = (pids) => ({
  status: "complete",
  scope: { kind: "point", requestedPids: pids },
  members: pids.map((pid) => ({
    pid, processIdentity: `fixture:${pid}`, state: "live",
  })),
});

/** Every fixture names its host and clears the floor override, so a build
 * host policy or variable on the machine that runs these tests never decides
 * their floor or reclamation. */
const SHARED_HOST = Object.freeze({ DURE_SHARED_BUILD_HOST: "1", DURE_BUILD_FLOOR_GIB: "" });
const PERSONAL_HOST = Object.freeze({ DURE_SHARED_BUILD_HOST: "0", DURE_BUILD_FLOOR_GIB: "" });

describe("build storage admission", () => {
  it("keeps no floor and reserves nothing only on a disposable GitHub-hosted runner", () => {
    // The CLI control-plane build after a hosted release build: 37.6 GiB free.
    const options = (environment) => ({
      environment,
      label: "Dure CLI control-plane build",
      requestedBytes: buildStorageClass("cli").budgetBytes,
      observeAvailableBytes: () => 37.6 * GIB,
      reclaimOutputs: () => ({ availableAfter: 37.6 * GIB, removed: [], removedBytes: 0 }),
      reserve: vi.fn(({ availableBytes, floorBytes, requestedBytes }) =>
        availableBytes >= floorBytes + requestedBytes
          ? { ok: true, reservation: { release() {} } }
          : { ok: false, reason: "insufficient_unreserved_space", reservedBytes: 0 }),
      log: () => {},
    });
    const hosted = options({ RUNNER_ENVIRONMENT: "github-hosted", ...SHARED_HOST });
    expect(ensureHeadroom(hosted)).toMatchObject({ ok: true, reservation: null });
    expect(hosted.reserve).not.toHaveBeenCalled();
    const shared = options({ RUNNER_ENVIRONMENT: "self-hosted", ...SHARED_HOST });
    expect(ensureHeadroom(shared)).toMatchObject({ ok: false, reservation: null });
    expect(shared.reserve).toHaveBeenCalledWith(expect.objectContaining({
      floorBytes: 60 * GIB, requestedBytes: 4 * GIB,
    }));
  });

  it.each([0, 4 * GIB])("preserves caches and refuses low capacity with requested bytes %s", (requestedBytes) => {
    const reclaimOutputs = vi.fn(() => ({
      availableAfter: 200 * GIB, removed: [], removedBytes: 0,
    }));
    const reserve = vi.fn(() => ({
      ok: false, reason: "insufficient_unreserved_space", reservedBytes: 20 * GIB,
    }));
    const result = ensureHeadroom({
      environment: { DURE_BUILD_PRESERVE_CACHES: "1", ...SHARED_HOST },
      label: "fixture", requestedBytes, floorBytes: 60 * GIB,
      observeAvailableBytes: () => 50 * GIB,
      reclaimOutputs, reserve, log: () => {},
    });
    expect(result).toMatchObject({ ok: false, report: null, availableBytes: 50 * GIB, reservation: null });
    expect(result.message).toContain("Cache preservation is enabled");
    expect(result.message).toContain(requestedBytes > 0 ? "84.0 GiB" : "60.0 GiB");
    expect(result.message).toContain("pnpm disk:status");
    expect(reclaimOutputs).not.toHaveBeenCalled();
    expect(reserve).toHaveBeenCalledTimes(requestedBytes > 0 ? 1 : 0);
  });

  it("keeps preservation through runner admission and admitted child builds without lowering budgets", () => {
    const environment = { DURE_BUILD_PRESERVE_CACHES: "1", ...SHARED_HOST };
    const reclaimOutputs = vi.fn();
    const release = vi.fn();
    let available = 1;
    const reserve = vi.fn(({ requestedBytes, floorBytes }) => available >= requestedBytes + floorBytes
      ? { ok: true, reservation: { release } }
      : { ok: false, reason: "insufficient_unreserved_space", reservedBytes: 0 });
    const admit = (options) => ensureHeadroom({
      ...options, observeAvailableBytes: () => available, reclaimOutputs, log: () => {},
      reserve,
    });
    const run = vi.fn(() => ({ status: 0 }));
    const invoke = () => runWithBuildStorage(["frontend", "--", "fixture"], { environment, admit, run });
    expect(invoke).toThrow("Cache preservation is enabled");
    expect(run).not.toHaveBeenCalled();
    expect(reclaimOutputs).not.toHaveBeenCalled();
    expect(reserve).toHaveBeenCalledWith(expect.objectContaining({
      requestedBytes: buildStorageClass("frontend").budgetBytes, floorBytes: 60 * GIB,
    }));
    available = 200 * GIB;
    expect(invoke()).toBe(0);
    expect(run.mock.calls[0][2].env.DURE_BUILD_PRESERVE_CACHES).toBe("1");
    expect(release).toHaveBeenCalledOnce();
  });

  it("reports the holding worktree and refuses the runner until its real lease is released", () => {
    const root = mkdtempSync(join(tmpdir(), "dure-storage-refusal-"));
    const repository = join(root, "repository");
    const worktree = join(root, "worker");
    const reservationRoot = join(root, "reservations");
    const environment = withoutLocalGitOverrides({
      ...process.env,
      ...SHARED_HOST,
      DURE_BUILD_PRESERVE_CACHES: "",
      RUNNER_ENVIRONMENT: "",
      HOME: join(root, "home"),
      DURE_HOME: join(root, "dure-home"),
      HMUX_DISCOVERY_ROOT: join(root, "hmux-discovery"),
      GIT_CONFIG_NOSYSTEM: "1",
      GIT_CONFIG_GLOBAL: join(root, "no-global-config"),
    });
    mkdirSync(repository);
    mkdirSync(environment.HOME);
    const git = (...args) => execFileSync("git", args, {
      cwd: repository,
      env: environment,
      stdio: "pipe",
    });
    const reclaimOutputs = vi.fn(() => ({
      availableAfter: 77 * GIB, removed: [], removedBytes: 0,
    }));
    let held;
    try {
      git("init", "--quiet");
      git(
        "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
        "commit", "--allow-empty", "-m", "fixture",
      );
      git("worktree", "add", "-b", "worker", worktree);
      mkdirSync(join(worktree, "target"));
      const canary = join(worktree, "target", "keep-cache");
      writeFileSync(canary, "untouched cache");
      const common = {
        environment: SHARED_HOST,
        reservationRoot,
        reclaimOutputs,
        log: () => {},
        observeAvailableBytes: () => 100 * GIB,
      };
      held = ensureHeadroom({
        ...common,
        cwd: worktree,
        label: "custom build",
        buildClass: "dev",
        reservationOptions: {
          pid: 41, ownerIdentity: "fixture:41", observeProcesses, nowMs: 1_000,
        },
      });
      expect(held.ok).toBe(true);
      expect(held.reservation.record.cwd).toBe(worktree);
      const run = vi.fn(() => ({ status: 0 }));
      const invoke = () => runWithBuildStorage(
        ["cli", "--", "fixture-command"],
        {
          cwd: repository, environment, run,
          admit: (options) => ensureHeadroom({
            ...common, ...options, observeAvailableBytes: () => 77 * GIB,
            reservationOptions: {
              pid: 42, ownerIdentity: "fixture:42", observeProcesses, nowMs: 121_000,
            },
          }),
        },
      );
      let refusal;
      try {
        invoke();
      } catch (error) {
        refusal = error.message;
      }
      expect(refusal).toContain("needs 84.0 GiB of free space");
      expect(run).not.toHaveBeenCalled();
      expect(reclaimOutputs).toHaveBeenCalledOnce();
      expect(refusal).toContain("pid=41 class=dev reserved=20.0 GiB age=2m");
      expect(refusal).toContain(`worktree=${JSON.stringify(worktree)}`);
      expect(refusal).not.toContain("pid=42");
      expect(refusal).not.toContain(held.reservation.record.token);
      expect(refusal).not.toContain("fixture-command");
      const activeLeases = () => inspectBuildStorageReservations({
        cwd: repository, reservationRoot, observeProcesses,
      }).active;
      expect(activeLeases()).toHaveLength(1);
      expect(held.reservation.release()).toBe(true);
      expect(invoke()).toBe(0);
      expect(run).toHaveBeenCalledOnce();
      expect(activeLeases()).toHaveLength(0);
      expect(readFileSync(canary, "utf8")).toBe("untouched cache");
    } finally {
      held?.reservation?.release();
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("admits a source tree outside git against its own volume", () => {
    // An exported source archive (`git archive`, a release tarball) has no
    // repository. Admission used to refuse it as an unresolvable volume.
    const root = mkdtempSync(join(tmpdir(), "dure-storage-export-"));
    const source = join(root, "source");
    const reservationRoot = join(root, "reservations");
    mkdirSync(source);
    const observeAvailableBytes = vi.fn(() => 100 * GIB);
    const reclaimOutputs = vi.fn();
    let admitted;
    try {
      admitted = ensureHeadroom({
        cwd: source,
        environment: SHARED_HOST,
        label: "Dure CLI control-plane build",
        log: () => {},
        observeAvailableBytes,
        reclaimOutputs,
        requestedBytes: buildStorageClass("cli").budgetBytes,
        reservationRoot,
        reservationOptions: {
          pid: 41, ownerIdentity: "fixture:41", observeProcesses, nowMs: 1_000,
        },
      });
      expect(admitted).toMatchObject({ ok: true, availableBytes: 100 * GIB });
      expect(observeAvailableBytes).toHaveBeenCalledWith(source);
      expect(admitted.reservation.record.cwd).toBe(source);
      expect(inspectBuildStorageReservations({
        cwd: source, reservationRoot, observeProcesses,
      }).active).toHaveLength(1);
      expect(reclaimOutputs).not.toHaveBeenCalled();
    } finally {
      admitted?.reservation?.release();
      rmSync(root, { recursive: true, force: true });
    }
  });

  it.each([0, 4 * GIB])("refuses a short source tree outside git without reclaiming, requested bytes %s", (requestedBytes) => {
    const source = mkdtempSync(join(tmpdir(), "dure-storage-export-"));
    const reclaimOutputs = vi.fn();
    try {
      const result = ensureHeadroom({
        cwd: source,
        environment: SHARED_HOST,
        floorBytes: 60 * GIB,
        label: "fixture build",
        log: () => {},
        observeAvailableBytes: () => 50 * GIB,
        reclaimOutputs,
        requestedBytes,
        reserve: () => ({
          ok: false, reason: "insufficient_unreserved_space", reservedBytes: 0,
        }),
      });
      expect(result).toMatchObject({ ok: false, report: null, availableBytes: 50 * GIB });
      expect(result.message).toContain(
        `needs ${requestedBytes > 0 ? "64.0" : "60.0"} GiB free; this volume has 50.0 GiB`,
      );
      expect(result.message).toContain(`No git checkout could be read at ${source}`);
      // The disk tools inspect registered worktrees and cannot run here.
      expect(result.message).not.toContain("pnpm disk:");
      expect(reclaimOutputs).not.toHaveBeenCalled();
    } finally {
      rmSync(source, { recursive: true, force: true });
    }
  });

  it("reports a changed authority failure after reclaim without claiming only a space shortage", () => {
    const reserve = vi.fn()
      .mockReturnValueOnce({ ok: false, reason: "insufficient_unreserved_space", reservedBytes: 20 })
      .mockReturnValueOnce({ ok: false, reason: "reservation_state_invalid", reservedBytes: 20 });
    const result = ensureHeadroom({
      environment: SHARED_HOST, requestedBytes: 4, floorBytes: 60, log: () => {}, reserve,
      observeAvailableBytes: () => 77,
      reclaimOutputs: () => ({ availableAfter: 77, removed: [], removedBytes: 0 }),
    });
    expect(result.message).toContain("reservation_state_invalid");
    expect(result.message).not.toContain("it needs");
    expect(reserve).toHaveBeenCalledTimes(2);
  });

  it("reuses one injected safe reclaimer for the legacy floor path", () => {
    const reclaimOutputs = vi.fn(() => ({
      availableAfter: 120,
      removed: [{ path: "/generated/target" }],
      removedBytes: 70,
    }));
    const result = ensureHeadroom({
      cwd: process.cwd(),
      environment: SHARED_HOST,
      floorBytes: 100,
      goalBytes: 200,
      label: "fixture",
      log: () => {},
      observeAvailableBytes: () => 50,
      reclaimOutputs,
    });

    expect(result).toMatchObject({ ok: true, availableBytes: 120 });
    expect(reclaimOutputs).toHaveBeenCalledWith({
      cwd: process.cwd(),
      apply: true,
      floorBytes: 100,
      goalBytes: 200,
    });
  });

  it("fails a budgeted build closed without authoritative physical capacity", () => {
    const reclaimOutputs = vi.fn();
    const result = ensureHeadroom({
      cwd: process.cwd(),
      environment: SHARED_HOST,
      label: "fixture build",
      observeAvailableBytes: () => null,
      reclaimOutputs,
      requestedBytes: 10,
      reserve: () => ({
        ok: false,
        reason: "available_space_unknown",
        reservation: null,
        reservedBytes: null,
      }),
    });

    expect(result.ok).toBe(false);
    expect(result.message).toContain("was not started");
    expect(reclaimOutputs).not.toHaveBeenCalled();
  });

  it("states the total free space a refused build needs, not only the floor", () => {
    // The refusal used to print the floor beside physical free space. Whenever
    // the request and peer reservations were what pushed unreserved capacity
    // under the floor — the common case — it read as a contradiction: "below
    // the 60.0 GiB floor (physical 103.8 GiB)". Name the sum it is compared to.
    const messages = [];
    const result = ensureHeadroom({
      cwd: process.cwd(),
      environment: SHARED_HOST,
      floorBytes: 60 * GIB,
      label: "fixture build",
      log: (line) => messages.push(line),
      observeAvailableBytes: () => 70 * GIB,
      reclaimOutputs: () => ({
        availableAfter: 70 * GIB,
        removed: [],
        removedBytes: 0,
      }),
      requestedBytes: 20 * GIB,
      reserve: () => ({
        ok: false,
        reason: "insufficient_unreserved_space",
        reservation: null,
        reservedBytes: 5 * GIB,
      }),
    });

    expect(result.ok).toBe(false);
    // 60 floor + 20 request + 5 held by peers = 85, against 70.0 GiB free.
    expect(result.message).toContain("needs 85.0 GiB of free space");
    expect(result.message).toContain("this volume has 70.0 GiB");
    expect(result.message).toContain(
      "60.0 GiB floor + 20.0 GiB for this build + 5.0 GiB reserved",
    );
    expect(messages.join("\n")).toContain("needs 85.0 GiB free");
  });

  it("turns the shared result into one throwing launch boundary", () => {
    expect(() =>
      assertHeadroom({}, () => ({ ok: false, message: "fixture refusal" })),
    ).toThrow("fixture refusal");
  });

  it("uses the no-op GC's physical observation, not its cache total or success flag", () => {
    const reserve = vi.fn(() => ({
      ok: false,
      reason: "insufficient_unreserved_space",
      reservation: null,
      reservedBytes: 0,
    }));
    const result = ensureHeadroom({
      cwd: process.cwd(),
      environment: SHARED_HOST,
      floorBytes: 60,
      goalBytes: 120,
      requestedBytes: 20,
      log: () => {},
      observeAvailableBytes: () => 200,
      reserve,
      reclaimOutputs: () => ({
        availableAfter: 70,
        totalCacheAfter: 0,
        removed: [],
        removedBytes: 0,
        satisfied: true,
      }),
    });

    expect(reserve).toHaveBeenCalledTimes(2);
    expect(reserve.mock.calls.map(([request]) => request.availableBytes)).toEqual([200, 70]);
    expect(result.ok).toBe(false);
    expect(result.availableBytes).toBe(70);
  });
});

describe("class build sizing", () => {
  const warmOutput = (bytes, redirect = null) => vi.fn(() => ({
    bytes,
    targets: bytes > 0 ? [{ path: "src-tauri/target", bytes }] : [],
    redirect,
  }));
  /** Admits exactly when physical space covers the floor and the request. */
  const admit = ({ available, warm, ...options }) => {
    const messages = [];
    const reserve = vi.fn(({ availableBytes, floorBytes, requestedBytes }) =>
      availableBytes >= floorBytes + requestedBytes
        ? { ok: true, reservation: { release() {} } }
        : { ok: false, reason: "insufficient_unreserved_space", reservedBytes: 0 });
    const result = ensureHeadroom({
      environment: SHARED_HOST,
      label: "qa build",
      buildClass: "qa",
      observeAvailableBytes: () => available,
      observeWarmOutput: warm,
      reclaimOutputs: () => ({ availableAfter: available, removed: [], removedBytes: 0 }),
      reserve,
      log: (line) => messages.push(line),
      ...options,
    });
    return { result, reserve, messages };
  };

  it("admits a warm rebuild where a fresh build of the same class is refused", () => {
    // 60 GiB floor + (50 GiB budget - 20 GiB warm) = 90 GiB.
    const warm = admit({ available: 90 * GIB, warm: warmOutput(20 * GIB) });
    expect(warm.result).toMatchObject({ ok: true, availableBytes: 90 * GIB });
    expect(warm.reserve).toHaveBeenCalledWith(expect.objectContaining({
      buildClass: "qa", requestedBytes: 30 * GIB,
    }));
    expect(warm.messages).toEqual([
      "qa build: reserved 30.0 GiB (50.0 GiB qa budget − 20.0 GiB warm output in " +
        "src-tauri/target) for this build; 90.0 GiB free.",
    ]);

    const fresh = admit({ available: 90 * GIB, warm: warmOutput(0) });
    expect(fresh.result.ok).toBe(false);
    expect(fresh.result.message).toContain(
      "needs 110.0 GiB of free space and this volume has 90.0 GiB",
    );
    expect(fresh.result.message).toContain(
      "Requirement: 60.0 GiB floor + 50.0 GiB (50.0 GiB qa budget; no warm cargo output) " +
        "for this build + 0 MiB reserved by other builds.",
    );
  });

  it("names the warm output it counted when a warm rebuild is still short", () => {
    // The #1278 QA worktree held 16.5 GiB and was refused at 86-94 GiB free.
    const { result, messages } = admit({ available: 90 * GIB, warm: warmOutput(16.5 * GIB) });
    const request = "33.5 GiB (50.0 GiB qa budget − 16.5 GiB warm output in src-tauri/target)";
    expect(result.ok).toBe(false);
    expect(result.message).toContain("needs 93.5 GiB of free space and this volume has 90.0 GiB");
    expect(result.message).toContain(`60.0 GiB floor + ${request} for this build`);
    expect(messages[0]).toContain(`needs 93.5 GiB free — 60.0 GiB floor + ${request} for this build`);
  });

  it("names the warm output when cache preservation refuses without reclaiming", () => {
    const { result } = admit({
      available: 90 * GIB,
      warm: warmOutput(16.5 * GIB),
      environment: { DURE_BUILD_PRESERVE_CACHES: "1", ...SHARED_HOST },
    });
    expect(result.message).toContain("it needs 93.5 GiB free; this volume has 90.0 GiB.");
    expect(result.message).toContain(
      "Requirement: 60.0 GiB floor + 33.5 GiB (50.0 GiB qa budget − 16.5 GiB warm output",
    );
    expect(result.message).toContain("Cache preservation is enabled");
  });

  it("raises a very warm rebuild to the minimum request", () => {
    const { reserve, messages } = admit({ available: 200 * GIB, warm: warmOutput(48 * GIB) });
    expect(reserve.mock.calls[0][0].requestedBytes).toBe(8 * GIB);
    expect(messages[0]).toContain(
      "8.0 GiB (50.0 GiB qa budget − 48.0 GiB warm output in src-tauri/target, raised to the minimum)",
    );
  });

  it("says why nothing was counted when cargo output leaves the checkout", () => {
    const { reserve, messages } = admit({
      available: 200 * GIB, warm: warmOutput(0, "CARGO_TARGET_DIR"),
    });
    expect(reserve.mock.calls[0][0].requestedBytes).toBe(50 * GIB);
    expect(messages[0]).toContain(
      "50.0 GiB (50.0 GiB qa budget; no warm output counted, CARGO_TARGET_DIR moves cargo output elsewhere)",
    );
  });

  it("keeps an explicit request and a disposable runner's zero unsized", () => {
    const warm = warmOutput(20 * GIB);
    const helper = admit({ available: 200 * GIB, warm, requestedBytes: 512 * 1024 * 1024 });
    expect(helper.reserve.mock.calls[0][0].requestedBytes).toBe(512 * 1024 * 1024);
    expect(helper.messages).toEqual([]);
    const hosted = admit({
      available: 46 * GIB,
      warm,
      requestedBytes: 512 * 1024 * 1024,
      environment: { RUNNER_ENVIRONMENT: "github-hosted" },
    });
    expect(hosted.result).toMatchObject({ ok: true, reservation: null });
    expect(hosted.reserve).not.toHaveBeenCalled();
    expect(warm).not.toHaveBeenCalled();
  });

  it("lets a nested build adopt its warm-sized ancestor's reservation by class", () => {
    // `tauri build` runs `pnpm build` (full), which runs `pnpm build:frontend`.
    // Each measures warm output on its own; the outer request may be the
    // minimum while a nested request comes out larger.
    const source = mkdtempSync(join(tmpdir(), "dure-storage-nested-"));
    const reservationRoot = join(source, ".reservations");
    const admitNested = (buildClass, warmBytes, pid, environment = {}) => ensureHeadroom({
      cwd: source,
      environment: { ...SHARED_HOST, ...environment },
      label: `${buildClass} build`,
      buildClass,
      log: () => {},
      observeAvailableBytes: () => 100 * GIB,
      observeWarmOutput: () => ({
        bytes: warmBytes, targets: [{ path: "src-tauri/target", bytes: warmBytes }], redirect: null,
      }),
      reclaimOutputs: vi.fn(),
      reservationRoot,
      reservationOptions: {
        pid, ownerIdentity: `fixture:${pid}`, observeProcesses, nowMs: 1_000,
      },
    });
    let outer;
    let small;
    let larger;
    try {
      outer = admitNested("full", 45 * GIB, 41);
      expect(outer.reservation.record).toMatchObject({
        buildClass: "full", requestedBytes: 8 * GIB,
      });
      const inherited = { [BUILD_STORAGE_RESERVATION_ENV]: outer.reservation.capability };
      for (const [buildClass, warmBytes] of [["full", 40 * GIB], ["frontend", 0]]) {
        const nested = admitNested(buildClass, warmBytes, 42, inherited);
        expect(nested).toMatchObject({ ok: true });
        expect(nested.reservation).toMatchObject({ owned: false, record: outer.reservation.record });
      }
      const reservedBytes = () => inspectBuildStorageReservations({
        cwd: source, reservationRoot, observeProcesses,
      }).reservedBytes;
      expect(reservedBytes()).toBe(8 * GIB);
      outer.reservation.release();

      // A smaller class never covers a larger one, however warm that one is.
      small = admitNested("frontend", 0, 43);
      larger = admitNested("full", 45 * GIB, 44, {
        [BUILD_STORAGE_RESERVATION_ENV]: small.reservation.capability,
      });
      expect(larger.reservation).toMatchObject({
        owned: true, record: { buildClass: "full", requestedBytes: 8 * GIB },
      });
      expect(reservedBytes()).toBe(18 * GIB);
    } finally {
      for (const lease of [outer, small, larger]) lease?.reservation?.release();
      rmSync(source, { recursive: true, force: true });
    }
  });

  it("counts the warm targets of the building worktree, not of the main checkout", () => {
    // Git reports the worktree by its real path (macOS /var is a link).
    const root = realpathSync(mkdtempSync(join(tmpdir(), "dure-storage-warm-")));
    const repository = join(root, "repository");
    const worktree = join(root, "worker");
    const environment = withoutLocalGitOverrides({
      ...process.env,
      GIT_CONFIG_NOSYSTEM: "1",
      GIT_CONFIG_GLOBAL: join(root, "no-global-config"),
    });
    const git = (...args) => execFileSync("git", args, {
      cwd: repository, env: environment, stdio: "pipe",
    });
    const warmTarget = (checkout, workspace) => {
      const target = join(checkout, workspace, "target");
      mkdirSync(join(target, "debug"), { recursive: true });
      writeFileSync(
        join(target, "CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n" +
          "# This file is a cache directory tag created by cargo.\n",
      );
      writeFileSync(join(target, "debug", "dure.d"), "dure: src/main.rs\n");
    };
    const measured = [];
    try {
      mkdirSync(repository);
      git("init", "--quiet");
      git(
        "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
        "commit", "--allow-empty", "-m", "fixture",
      );
      git("worktree", "add", "-b", "worker", worktree);
      warmTarget(worktree, "src-tauri");
      warmTarget(worktree, "crates/dure-app");
      // The main checkout's output is another build's, and `dev` builds
      // only src-tauri: neither may lower this request.
      warmTarget(repository, "src-tauri");
      const { reserve, messages } = admit({
        cwd: worktree,
        label: "app:dev",
        buildClass: "dev",
        available: 200 * GIB,
        warm: (options) => observeWarmBuildOutput({
          ...options,
          measure: (paths) => {
            measured.push(...paths);
            return paths.map((path) => ({ path, bytes: 6 * GIB }));
          },
        }),
      });
      expect(measured).toEqual([join(worktree, "src-tauri", "target")]);
      expect(reserve.mock.calls[0][0]).toMatchObject({
        buildClass: "dev", requestedBytes: 14 * GIB, ownerCwd: worktree,
      });
      expect(messages).toEqual([
        "app:dev: reserved 14.0 GiB (20.0 GiB dev budget − 6.0 GiB warm output in " +
          "src-tauri/target) for this build; 200.0 GiB free.",
      ]);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
});

describe("build host policy in admission", () => {
  /** Admits exactly when physical space covers the floor and the request. */
  const reserveWhenCovered = () => vi.fn(({ availableBytes, floorBytes, requestedBytes }) =>
    availableBytes >= floorBytes + requestedBytes
      ? { ok: true, reservation: { release() {} } }
      : { ok: false, reason: "insufficient_unreserved_space", reservedBytes: 0 });
  const admit = ({ available, environment, ...options }) => {
    const reserve = reserveWhenCovered();
    const reclaimOutputs = vi.fn(() => ({
      availableAfter: available, removed: [], removedBytes: 0,
    }));
    const result = ensureHeadroom({
      environment,
      label: "full build",
      buildClass: "full",
      log: () => {},
      observeAvailableBytes: () => available,
      observeWarmOutput: () => ({ bytes: 0, targets: [], redirect: null }),
      reclaimOutputs,
      reserve,
      ...options,
    });
    return { result, reserve, reclaimOutputs };
  };

  it("refuses on a personal machine without removing other worktrees' outputs", () => {
    const { result, reserve, reclaimOutputs } = admit({
      available: 40 * GIB, environment: PERSONAL_HOST,
    });
    expect(reserve).toHaveBeenCalledOnce();
    expect(reserve.mock.calls[0][0]).toMatchObject({
      floorBytes: 10 * GIB, requestedBytes: 50 * GIB,
    });
    expect(reclaimOutputs).not.toHaveBeenCalled();
    expect(result).toMatchObject({ ok: false, report: null, availableBytes: 40 * GIB });
    expect(result.message.split("\n")).toEqual([
      "full build was not started — it needs 60.0 GiB free; this volume has 40.0 GiB.",
      "Requirement: 10.0 GiB floor + 50.0 GiB (50.0 GiB full budget; no warm cargo output) " +
        "for this build + 0 MiB reserved by other builds.",
      "Build outputs of other worktrees are not removed automatically on this machine.",
      // The fixture reservation reports no holders.
      "Reservation holder details unavailable.",
      "To see which landed, clean, idle build outputs would free it: pnpm disk:gc --goal=60",
      "To remove them: pnpm disk:gc --apply --goal=60",
      "Retry after capacity or the listed reservations change.",
    ]);
  });

  it("admits a frontend build on a personal machine above its small floor", () => {
    // 5 GiB frontend floor + 10 GiB frontend budget.
    const frontend = (available) => admit({
      available, environment: PERSONAL_HOST, label: "frontend build", buildClass: "frontend",
    });
    const admitted = frontend(15 * GIB);
    expect(admitted.result.ok).toBe(true);
    expect(admitted.reserve.mock.calls[0][0]).toMatchObject({
      floorBytes: 5 * GIB, requestedBytes: 10 * GIB,
    });
    const refused = frontend(14 * GIB);
    expect(refused.result.ok).toBe(false);
    expect(refused.result.message).toContain("it needs 15.0 GiB free; this volume has 14.0 GiB.");
    expect(refused.result.message).toContain("pnpm disk:gc --apply --goal=15");
    expect(refused.reclaimOutputs).not.toHaveBeenCalled();
  });

  it("keeps the shared host's floor and reclaims for a frontend build there", () => {
    const { result, reserve, reclaimOutputs } = admit({
      available: 40 * GIB, environment: SHARED_HOST, label: "frontend build", buildClass: "frontend",
    });
    expect(reserve.mock.calls[0][0]).toMatchObject({ floorBytes: 60 * GIB });
    expect(reclaimOutputs).toHaveBeenCalledWith(expect.objectContaining({
      apply: true, floorBytes: 70 * GIB, goalBytes: 130 * GIB,
    }));
    expect(result.message).toContain("needs 70.0 GiB of free space");
  });

  it("refuses a short build outside the classes on a personal machine without reclaiming", () => {
    const { result, reserve, reclaimOutputs } = admit({
      available: 6 * GIB, environment: PERSONAL_HOST, buildClass: undefined,
    });
    expect(reserve).not.toHaveBeenCalled();
    expect(reclaimOutputs).not.toHaveBeenCalled();
    expect(result.message).toContain("it needs 10.0 GiB free; this volume has 6.0 GiB.");
    expect(result.message).toContain("pnpm disk:gc --apply --goal=10");
  });

  it("replaces the host floor with DURE_BUILD_FLOOR_GIB", () => {
    const personal = admit({
      available: 100 * GIB, environment: { ...PERSONAL_HOST, DURE_BUILD_FLOOR_GIB: "30" },
    });
    expect(personal.reserve.mock.calls[0][0]).toMatchObject({ floorBytes: 30 * GIB });
    expect(personal.result.ok).toBe(true);
    const shared = admit({
      available: 100 * GIB, environment: { ...SHARED_HOST, DURE_BUILD_FLOOR_GIB: "20" },
    });
    expect(shared.reserve.mock.calls[0][0]).toMatchObject({ floorBytes: 20 * GIB });
    expect(shared.result.ok).toBe(true);
  });

  it("follows the host policy file when no variable is set", () => {
    const root = mkdtempSync(join(tmpdir(), "dure-build-host-admission-"));
    try {
      const hostPolicyPath = join(root, "build-storage-host.json");
      const missing = admit({ available: 40 * GIB, environment: {}, hostPolicyPath });
      expect(missing.reserve.mock.calls[0][0]).toMatchObject({ floorBytes: 10 * GIB });
      expect(missing.reclaimOutputs).not.toHaveBeenCalled();
      writeFileSync(hostPolicyPath, '{"host": "shared"}\n');
      const shared = admit({ available: 40 * GIB, environment: {}, hostPolicyPath });
      expect(shared.reserve.mock.calls[0][0]).toMatchObject({ floorBytes: 60 * GIB });
      expect(shared.reclaimOutputs).toHaveBeenCalledOnce();
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("refuses an invalid host setting before observing the volume", () => {
    const observeAvailableBytes = vi.fn();
    const { result, reserve } = admit({
      environment: { DURE_SHARED_BUILD_HOST: "yes" }, observeAvailableBytes,
    });
    expect(result).toMatchObject({
      ok: false,
      message: "full build was not started — DURE_SHARED_BUILD_HOST must be 1 or 0",
      reservation: null,
    });
    expect(observeAvailableBytes).not.toHaveBeenCalled();
    expect(reserve).not.toHaveBeenCalled();
  });
});
