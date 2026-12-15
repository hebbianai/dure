import { describe, expect, it } from "vitest";
import { verifyChanged, verifyChangedSteps } from "./verify-changed.mjs";

const FORK_POINT = "a".repeat(40);
const MAC = { platform: "darwin", arch: "arm64" };
const WINDOWS = { platform: "win32", arch: "x64" };

function harness({
  paths,
  fork = { ref: "refs/remotes/upstream/main", sha: FORK_POINT },
  fails = [],
  status = "",
  spawnError = null,
  here = MAC,
  environment = { PATH: "/bin" },
}) {
  const calls = [];
  const lines = [];
  const code = verifyChanged({
    root: "/repo",
    environment,
    forkPoint: () => fork,
    collect: (base) => ({ paths, baseResolved: true, forkPoint: base }),
    run: (command, args, options) => {
      if (command === "git") return { status: 0, stdout: status };
      calls.push({ command, args, env: options.env, cwd: options.cwd });
      if (spawnError && command === spawnError.command) return { status: null, error: spawnError.error };
      return { status: fails.some((label) => args.join(" ").includes(label)) ? 1 : 0 };
    },
    log: (line) => lines.push(line),
    pathExists: (path) => !path.endsWith("deleted.ts"),
    here,
  });
  return { code, calls, output: lines.join("\n") };
}

describe("verify:changed", () => {
  it("runs nothing for a change that selects no check", () => {
    expect(verifyChangedSteps({ forkPoint: FORK_POINT, paths: ["README.md"], scopes: [] })).toEqual([]);
    const { code, calls, output } = harness({ paths: ["README.md"] });
    expect(code).toBe(0);
    expect(calls).toEqual([]);
    expect(output).toContain("The change selects no check.");
  });

  it("compares the architecture and the script tests with the fork point", () => {
    const { code, calls } = harness({ paths: ["scripts/example.mjs"] });
    expect(code).toBe(0);
    expect(calls.map(({ args }) => args[0])).toEqual([
      "scripts/check-architecture-fitness.mjs",
      "scripts/run-changed-script-tests.mjs",
    ]);
    expect(calls[0].env).toMatchObject({ PATH: "/bin", DURE_ARCHITECTURE_BASE_SHA: FORK_POINT });
    expect(calls[1].env).toMatchObject({ PATH: "/bin", DURE_VERIFICATION_BASE_SHA: FORK_POINT });
    expect(calls.every(({ cwd }) => cwd === "/repo")).toBe(true);
  });

  it("runs the frontend tests related to the changed src files that still exist", () => {
    const { calls, output } = harness({ paths: ["src/lib/a.ts", "src/lib/deleted.ts"] });
    expect(calls.map(({ command }) => command)).toEqual([process.execPath, "corepack"]);
    expect(calls[1].args).toEqual([
      "pnpm", "exec", "vitest", "related", "--run", "--project", "src", "src/lib/a.ts",
    ]);
    // The frontend suite builds and type-checks too, so it is still listed.
    expect(output).toContain("which this command does not run:\n  frontend");
  });

  it("says what the script tests need", () => {
    expect(harness({ paths: ["scripts/example.mjs"] }).output).toContain(
      "▶ script tests (needs macOS or Linux; Rust from rust-toolchain.toml)",
    );
  });

  it("on Windows, starts corepack through the command interpreter and lists the script tests", () => {
    const { code, calls, output } = harness({
      paths: ["src/lib/a.ts", "scripts/example.mjs"],
      here: WINDOWS,
      environment: { PATH: "C:\\bin", ComSpec: "C:\\cmd.exe" },
    });
    expect(code).toBe(0);
    expect(calls.map(({ command }) => command)).toEqual([process.execPath, "C:\\cmd.exe"]);
    expect(calls[1].args.slice(0, 6)).toEqual(["/d", "/s", "/c", "corepack", "pnpm", "exec"]);
    expect(output).not.toContain("▶ script tests");
    expect(output).toMatch(
      /script-tests +→ pnpm verify:push:script-tests\n +needs macOS or Linux; Rust from rust-toolchain\.toml: not this computer/,
    );
  });

  it("says why a step could not start and counts it as failed", () => {
    const { code, output } = harness({
      paths: ["src/lib/a.ts"],
      spawnError: { command: "corepack", error: new Error("spawnSync corepack ENOENT") },
    });
    expect(code).toBe(1);
    expect(output).toContain("corepack could not start: spawnSync corepack ENOENT");
    expect(output).toContain("verify:changed failed: frontend tests related to 1 changed src file(s).");
  });

  it("runs every step after a failure and names the ones that failed", () => {
    const { code, calls, output } = harness({
      paths: ["src/lib/a.ts", "scripts/example.mjs"],
      fails: ["check-architecture-fitness", "vitest"],
    });
    expect(code).toBe(1);
    expect(calls).toHaveLength(3);
    expect(output).toContain(
      "verify:changed failed: architecture check, frontend tests related to 1 changed src file(s).",
    );
  });

  it("lists the other suites with what they need, but not the script tests it ran", () => {
    const { output } = harness({ paths: ["scripts/example.mjs", "crates/dure-relay/src/lib.rs"] });
    expect(output).toContain("  relay                    → pnpm verify:push:relay");
    expect(output).toContain("needs Rust from rust-toolchain.toml");
    expect(output).not.toContain("verify:push:script-tests");
  });

  it("says that the script tests leave out uncommitted changes", () => {
    expect(harness({ paths: ["scripts/example.mjs"], status: " M scripts/example.mjs\n" }).output)
      .toContain("except for the script tests, which choose from commits");
    expect(harness({ paths: ["scripts/example.mjs"] }).output).not.toContain("Uncommitted");
  });

  it("stops when it can't find the upstream main", () => {
    const { code, calls, output } = harness({
      paths: [],
      fork: { sha: null, reason: "no fetched main of a hebbianai/dure remote or of origin" },
    });
    expect(code).toBe(2);
    expect(calls).toEqual([]);
    expect(output).toContain("no fetched main of a hebbianai/dure remote or of origin.");
  });
});
