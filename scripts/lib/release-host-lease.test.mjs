import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  RELEASE_HOST_LEASE_ENV,
  holdReleaseHostLease,
  observeReleaseHostLease,
  releaseHostLeaseHolder,
  releaseHostLeasePath,
  releaseReleaseHostLease,
  waitForReleaseHostLease,
} from "./release-host-lease.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

function leasePath() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-lease-"));
  roots.push(root);
  return releaseHostLeasePath(root);
}

const MINUTE = 60_000;
const hold = (pathname, holder, nowMs, ttlMs = 10 * MINUTE) =>
  holdReleaseHostLease({ pathname, holder, label: "Release / build", ttlMs, nowMs });

describe("release host lease", () => {
  it("lives at one fixed path per account, held by the workflow run", () => {
    expect(releaseHostLeasePath("/Users/fixture")).toBe("/Users/fixture/.dure/release-host-lease-v1/lease.json");
    expect(releaseHostLeaseHolder({ GITHUB_REPOSITORY: "hebbianai/dure", GITHUB_RUN_ID: "46135424873", GITHUB_RUN_ATTEMPT: "2" }))
      .toBe("hebbianai/dure#46135424873");
    for (const environment of [{}, { GITHUB_REPOSITORY: "hebbianai/dure" }, { GITHUB_REPOSITORY: "a b/c", GITHUB_RUN_ID: "1" }, { GITHUB_REPOSITORY: "a/b", GITHUB_RUN_ID: "1; x" }]) {
      expect(() => releaseHostLeaseHolder(environment)).toThrow("release_host_lease_holder_unavailable");
    }
  });

  it("is held until it expires, and a refresh keeps its acquisition time", () => {
    const pathname = leasePath();
    expect(observeReleaseHostLease({ pathname, nowMs: 1_000 })).toEqual({ state: "free", pathname });
    expect(hold(pathname, "hebbianai/dure#1", 1_000)).toMatchObject({ replaced: null, lease: { acquiredAtUnixMs: 1_000, expiresAtUnixMs: 1_000 + 10 * MINUTE } });
    if (process.platform !== "win32") {
      expect(fs.statSync(path.dirname(pathname)).mode & 0o777).toBe(0o700);
      expect(fs.statSync(pathname).mode & 0o777).toBe(0o600);
    }
    expect(observeReleaseHostLease({ pathname, nowMs: 2_000 })).toMatchObject({ state: "held", lease: { holder: "hebbianai/dure#1", label: "Release / build" } });
    expect(hold(pathname, "hebbianai/dure#1", 5 * MINUTE, 60 * MINUTE)).toMatchObject({
      replaced: null, lease: { acquiredAtUnixMs: 1_000, expiresAtUnixMs: 65 * MINUTE },
    });
    expect(observeReleaseHostLease({ pathname, nowMs: 65 * MINUTE }).state).toBe("expired");
  });

  it("is taken over from another run, reporting a lease that run still held", () => {
    const pathname = leasePath();
    hold(pathname, "hebbianai/dure#1", 1_000);
    expect(hold(pathname, "hebbianai/dure#2", 2_000).replaced).toMatchObject({ holder: "hebbianai/dure#1" });
    expect(hold(pathname, "hebbianai/dure#3", 20 * MINUTE)).toMatchObject({ replaced: null, lease: { acquiredAtUnixMs: 20 * MINUTE } });
  });

  it("is released only by its holder", () => {
    const pathname = leasePath();
    hold(pathname, "hebbianai/dure#1", 1_000);
    expect(releaseReleaseHostLease({ pathname, holder: "hebbianai/dure#2" })).toBe(false);
    expect(observeReleaseHostLease({ pathname, nowMs: 2_000 }).state).toBe("held");
    expect(releaseReleaseHostLease({ pathname, holder: "hebbianai/dure#1" })).toBe(true);
    expect(observeReleaseHostLease({ pathname }).state).toBe("free");
    expect(releaseReleaseHostLease({ pathname, holder: "hebbianai/dure#1" })).toBe(false);
  });

  it("treats a malformed or unsafe lease as invalid, and refuses an unsafe directory", () => {
    const pathname = leasePath();
    hold(pathname, "hebbianai/dure#1", 1_000);
    for (const source of ["not json", JSON.stringify({ schemaVersion: 2 }), JSON.stringify({ schemaVersion: 1, holder: "", label: "x", acquiredAtUnixMs: 1, expiresAtUnixMs: 2 })]) {
      fs.writeFileSync(pathname, source);
      expect(observeReleaseHostLease({ pathname }).state).toBe("invalid");
    }
    if (process.platform === "win32") return;
    hold(pathname, "hebbianai/dure#1", 1_000);
    fs.chmodSync(pathname, 0o644);
    expect(observeReleaseHostLease({ pathname })).toMatchObject({ state: "invalid", reason: `release host lease file is unsafe: ${pathname}` });
    fs.chmodSync(path.dirname(pathname), 0o755);
    expect(() => hold(pathname, "hebbianai/dure#1", 1_000)).toThrow(`release host lease directory is unsafe: ${path.dirname(pathname)}`);
  });
});

describe("waiting for the release host lease", () => {
  it("does not wait for a free, expired or own lease", async () => {
    const pathname = leasePath();
    const sleep = vi.fn();
    const log = vi.fn();
    expect((await waitForReleaseHostLease({ pathname, sleep, log, now: () => 1_000 })).state).toBe("free");
    hold(pathname, "hebbianai/dure#1", 1_000);
    expect((await waitForReleaseHostLease({ pathname, sleep, log, now: () => 11 * MINUTE })).state).toBe("expired");
    const own = { [RELEASE_HOST_LEASE_ENV]: "hebbianai/dure#1" };
    expect((await waitForReleaseHostLease({ pathname, environment: own, sleep, log, now: () => 2_000 })).state).toBe("held");
    expect(sleep).not.toHaveBeenCalled();
    expect(log).not.toHaveBeenCalled();
  });

  it("waits while another release holds the host, until it is released", async () => {
    const pathname = leasePath();
    hold(pathname, "hebbianai/dure#7", 1_000, 600 * MINUTE);
    let clock = MINUTE;
    const sleep = vi.fn(async (ms) => {
      clock += ms;
      if (sleep.mock.calls.length === 25) releaseReleaseHostLease({ pathname, holder: "hebbianai/dure#7" });
    });
    const log = vi.fn();
    const observed = await waitForReleaseHostLease({ pathname, environment: {}, sleep, log, now: () => clock, pollMs: 30_000 });
    expect(observed.state).toBe("free");
    expect(sleep).toHaveBeenCalledTimes(25);
    expect(sleep.mock.calls.every(([ms]) => ms === 30_000)).toBe(true);
    // The first wait, one reminder ten minutes later, and the hand-back.
    expect(log.mock.calls.map(([line]) => line)).toEqual([
      `waiting while hebbianai/dure#7 (Release / build) holds this host, at most until ${new Date(1_000 + 600 * MINUTE).toISOString()}: ${pathname}`,
      `waiting while hebbianai/dure#7 (Release / build) holds this host, at most until ${new Date(1_000 + 600 * MINUTE).toISOString()}: ${pathname}`,
      "the release host lease is free; continuing",
    ]);
  });

  it("stops waiting when the lease expires, and never for an unreadable lease", async () => {
    const pathname = leasePath();
    hold(pathname, "hebbianai/dure#7", 1_000, MINUTE);
    let clock = 45_000;
    const sleep = vi.fn(async (ms) => { clock += ms; });
    expect((await waitForReleaseHostLease({ pathname, environment: {}, sleep, log: () => {}, now: () => clock })).state).toBe("expired");
    expect(sleep.mock.calls).toEqual([[16_000]]);
    fs.writeFileSync(pathname, "{");
    const log = vi.fn();
    expect((await waitForReleaseHostLease({ pathname, environment: {}, sleep, log, now: () => clock })).state).toBe("invalid");
    expect(log.mock.calls[0][0]).toMatch(/^not waiting for an unreadable lease/);
    expect(sleep).toHaveBeenCalledOnce();
  });
});
