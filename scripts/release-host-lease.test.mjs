import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, expect, test, vi } from "vitest";
import { observeReleaseHostLease, releaseHostLeasePath } from "./lib/release-host-lease.mjs";
import { runReleaseHostLease } from "./release-host-lease.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

function fixture(runId = "46135424873") {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-lease-cli-"));
  roots.push(root);
  const githubEnv = path.join(root, "github-env");
  fs.writeFileSync(githubEnv, "");
  const lines = [];
  return {
    githubEnv,
    lines,
    options: {
      pathname: releaseHostLeasePath(root),
      environment: {
        GITHUB_REPOSITORY: "hebbianai/dure", GITHUB_RUN_ID: runId, GITHUB_WORKFLOW: "Release",
        GITHUB_JOB: "build", GITHUB_ENV: githubEnv,
      },
      print: (line) => lines.push(line),
      nowMs: () => Date.parse("2026-11-28T12:00:00Z"),
    },
  };
}

test("hold takes the lease for this run and marks the job's later steps as its holder", async () => {
  const { githubEnv, lines, options } = fixture();
  await runReleaseHostLease(["hold", "--ttl-minutes", "600"], options);
  expect(observeReleaseHostLease({ pathname: options.pathname, nowMs: options.nowMs() + 1 })).toMatchObject({
    state: "held",
    lease: { holder: "hebbianai/dure#46135424873", label: "Release / build", expiresAtUnixMs: Date.parse("2026-11-28T22:00:00Z") },
  });
  expect(fs.readFileSync(githubEnv, "utf8")).toBe("DURE_RELEASE_HOST_LEASE_V1=hebbianai/dure#46135424873\n");
  expect(lines).toEqual([`hebbianai/dure#46135424873 holds the release host until 2026-11-28T22:00:00.000Z: ${options.pathname}`]);
});

test("a new run takes over a lease that an earlier run left behind, with a warning", async () => {
  const earlier = fixture("1");
  await runReleaseHostLease(["hold", "--ttl-minutes", "60"], earlier.options);
  const later = fixture("2");
  later.options.pathname = earlier.options.pathname;
  await runReleaseHostLease(["hold", "--ttl-minutes", "60"], later.options);
  expect(later.lines[0]).toBe("::warning::Took over the release host lease that hebbianai/dure#1 left behind");
});

test("release removes only this run's lease; path and wait need no run", async () => {
  const { lines, options } = fixture();
  await runReleaseHostLease(["hold", "--ttl-minutes", "60"], options);
  await runReleaseHostLease(["release"], { ...options, environment: { ...options.environment, GITHUB_RUN_ID: "9" } });
  expect(observeReleaseHostLease({ pathname: options.pathname, nowMs: options.nowMs() }).state).toBe("held");
  await runReleaseHostLease(["release"], options);
  expect(observeReleaseHostLease({ pathname: options.pathname }).state).toBe("free");
  expect(lines.slice(1)).toEqual([
    "hebbianai/dure#9 does not hold the release host lease",
    "released the release host lease of hebbianai/dure#46135424873",
  ]);
  const wait = vi.fn(async () => ({ state: "free" }));
  await runReleaseHostLease(["wait"], { ...options, environment: {}, wait });
  expect(wait).toHaveBeenCalledWith({ pathname: options.pathname, environment: {} });
  await runReleaseHostLease(["path"], { ...options, environment: {} });
  expect(lines.at(-1)).toBe(options.pathname);
});

test("refuses incomplete or unknown requests before touching the lease", async () => {
  const { options } = fixture();
  for (const args of [[], ["hold"], ["release", "--ttl-minutes", "5"], ["wait", "extra"], ["bogus"]]) {
    await expect(runReleaseHostLease(args, options)).rejects.toThrow(/usage|unknown command/);
  }
  for (const ttl of ["0", "-1", "1.5", "x"]) {
    await expect(runReleaseHostLease(["hold", `--ttl-minutes=${ttl}`], options)).rejects.toThrow("--ttl-minutes takes a positive whole number");
  }
  const { GITHUB_ENV: _, ...withoutEnv } = options.environment;
  await expect(runReleaseHostLease(["hold", "--ttl-minutes", "5"], { ...options, environment: withoutEnv })).rejects.toThrow("$GITHUB_ENV");
  await expect(runReleaseHostLease(["release"], { ...options, environment: {} })).rejects.toThrow("release_host_lease_holder_unavailable");
  expect(fs.existsSync(options.pathname)).toBe(false);
});
