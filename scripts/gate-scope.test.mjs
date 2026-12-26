import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { PUSH_GATE_ORDER } from "./lib/push-gate-contract.mjs";
import { collectScopeEvidence, describeScope, suiteLines } from "./gate-scope.mjs";

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");

describe("gate:scope advisory", () => {
  it("tells a documentation-only change that it has nothing to run", () => {
    const result = describeScope([
      "AGENTS.md",
      "docs/agents/worktree-rules.md",
      "marketing-labs/notes.md",
    ]);
    expect(result.scopes).toEqual([]);
    expect(result.commands).toEqual([]);
    expect(result).not.toHaveProperty("scopedCommand");
  });

  it("prints the gates in the order the runner executes them", () => {
    const result = describeScope(["src/App.tsx", "scripts/example.test.mjs"]);
    expect(result.scopes).toEqual(["frontend", "script-tests"]);
    expect(result.commands.map(({ command }) => command)).toEqual([
      "pnpm verify:push:frontend",
      "pnpm verify:push:script-tests",
    ]);
    expect(result).not.toHaveProperty("scopedCommand");
  });

  it("reports the fail-closed expansion instead of hiding it", () => {
    const result = describeScope(["some/unknown/thing.bin"]);
    expect(result.scopes).toEqual([...PUSH_GATE_ORDER]);
    expect(result).not.toHaveProperty("scopedCommand");
  });

  it("uses trusted root manifest evidence for a script-only advisory", () => {
    const before = JSON.stringify({ name: "dure", private: true, scripts: {} });
    const after = JSON.stringify({
      name: "dure",
      private: true,
      scripts: {
        "test:control-plane-self-heal":
          "sh scripts/qa/control-plane-self-heal-smoke.sh",
      },
    });

    const result = describeScope(["package.json"], {
      packageManifest: { before, after },
    });
    expect(result.scopes).toEqual(["qa-tooling", "script-tests"]);
  });

  it("reads the manifest pair from the exact Git fork point and worktree", () => {
    const before = JSON.stringify({ name: "dure", private: true, scripts: {} });
    const after = JSON.stringify({
      name: "dure",
      private: true,
      scripts: { "test:smoke": "sh scripts/qa/smoke.sh" },
    });
    const forkPoint = "a".repeat(40);
    const environment = { PATH: "/fixture/bin" };
    const gitCalls = [];
    const evidence = collectScopeEvidence(
      { baseResolved: true, forkPoint, paths: ["package.json"] },
      environment,
      {
        runGit(args, receivedEnvironment) {
          gitCalls.push(args);
          expect(receivedEnvironment).toBe(environment);
          if (args[0] === "rev-parse") return "/fixture/repository\n";
          if (args[0] === "show") return before;
          return null;
        },
        readFile(path, encoding) {
          expect(path).toBe("/fixture/repository/package.json");
          expect(encoding).toBe("utf8");
          return after;
        },
      },
    );

    expect(gitCalls).toEqual([
      ["rev-parse", "--show-toplevel"],
      ["show", `${forkPoint}:package.json`],
    ]);
    expect(evidence).toEqual({ packageManifest: { before, after } });
  });

  it("omits semantic evidence when the Git boundary is unresolved", () => {
    let invoked = false;
    expect(
      collectScopeEvidence(
        { baseResolved: false, forkPoint: "", paths: ["package.json"] },
        {},
        {
          runGit() {
            invoked = true;
            return null;
          },
          readFile() {
            invoked = true;
            return "";
          },
        },
      ),
    ).toEqual({});
    expect(invoked).toBe(false);
  });

  it("classifies a working-tree package script through the CLI boundary", () => {
    const fixture = mkdtempSync(join(tmpdir(), "dure-gate-scope-"));
    const runGit = (args) =>
      execFileSync("git", args, { cwd: fixture, encoding: "utf8" });
    try {
      runGit(["init", "--quiet"]);
      runGit(["config", "user.email", "gate-scope@example.invalid"]);
      runGit(["config", "user.name", "Gate Scope Fixture"]);
      runGit(["config", "commit.gpgsign", "false"]);
      writeFileSync(
        join(fixture, "package.json"),
        JSON.stringify({ name: "fixture", private: true, scripts: {} }),
      );
      runGit(["add", "package.json"]);
      runGit([
        "commit",
        "--quiet",
        "--no-gpg-sign",
        "--no-verify",
        "-m",
        "fixture base",
      ]);
      writeFileSync(
        join(fixture, "package.json"),
        JSON.stringify({
          name: "fixture",
          private: true,
          scripts: { "test:smoke": "sh scripts/qa/smoke.sh" },
        }),
      );

      const output = execFileSync(
        process.execPath,
        [
          join(repositoryRoot, "scripts/gate-scope.mjs"),
          "--base",
          "HEAD",
          "--json",
        ],
        { cwd: fixture, encoding: "utf8" },
      );
      const result = JSON.parse(output);
      expect(result.changedPaths).toEqual(["package.json"]);
      expect(result.scopes).toEqual(["qa-tooling", "script-tests"]);
    } finally {
      rmSync(fixture, { force: true, recursive: true });
    }
  });

  it("compares with where HEAD left the upstream main when no base is given", () => {
    const fixture = mkdtempSync(join(tmpdir(), "dure-gate-scope-upstream-"));
    const runGit = (args) =>
      execFileSync("git", args, { cwd: fixture, encoding: "utf8" }).trim();
    try {
      runGit(["init", "--quiet", "--initial-branch=main"]);
      runGit(["config", "user.email", "gate-scope@example.invalid"]);
      runGit(["config", "user.name", "Gate Scope Fixture"]);
      runGit(["config", "commit.gpgsign", "false"]);
      writeFileSync(join(fixture, "README.md"), "fixture\n");
      runGit(["add", "README.md"]);
      runGit(["commit", "--quiet", "--no-verify", "-m", "fork point"]);
      const forkPoint = runGit(["rev-parse", "HEAD"]);
      writeFileSync(join(fixture, "src.ts"), "export {};\n");
      runGit(["add", "src.ts"]);
      runGit(["commit", "--quiet", "--no-verify", "-m", "the change"]);
      // The fork's own main is behind; the upstream main is where HEAD left it.
      runGit(["remote", "add", "origin", "https://github.com/contributor/dure.git"]);
      runGit(["remote", "add", "upstream", "https://github.com/hebbianai/dure.git"]);
      runGit(["update-ref", "refs/remotes/upstream/main", forkPoint]);
      runGit(["update-ref", "refs/remotes/origin/main", "HEAD"]);

      const result = JSON.parse(
        execFileSync(
          process.execPath,
          [join(repositoryRoot, "scripts/gate-scope.mjs"), "--json"],
          { cwd: fixture, encoding: "utf8" },
        ),
      );
      expect(result.base).toBe("refs/remotes/upstream/main");
      expect(result.forkPoint).toBe(forkPoint);
      expect(result.changedPaths).toEqual(["src.ts"]);
    } finally {
      rmSync(fixture, { force: true, recursive: true });
    }
  });

  it("says what each suite needs and whether this computer can run it", () => {
    const { commands } = describeScope(["src/App.tsx", "src-tauri/src/main.rs"]);
    const desktop = commands.find(({ scope }) => scope === "desktop");
    expect(desktop.needs).toMatchObject({ host: "apple-silicon", onLinux: "verify:push:rust-linux" });

    const onMac = suiteLines(commands, { platform: "darwin", arch: "arm64" }).join("\n");
    expect(onMac).toContain("frontend                 → pnpm verify:push:frontend\n");
    expect(onMac).toMatch(
      /^ {29}needs a Mac with Apple silicon; Rust from rust-toolchain\.toml and 1\.85\.0$/m,
    );
    expect(onMac).not.toContain("not this computer");

    const onLinux = suiteLines(commands, { platform: "linux", arch: "x64" }).join("\n");
    expect(onLinux).toContain(
      "needs a Mac with Apple silicon; Rust from rust-toolchain.toml and 1.85.0: " +
        "not this computer; `pnpm verify:push:rust-linux` lints it here",
    );
    const onWindows = suiteLines(commands, { platform: "win32", arch: "x64" }).join("\n");
    expect(onWindows).toMatch(/and 1\.85\.0: not this computer$/m);
  });

  it("names the lint of hmux-client as the phone builds it for a change of its scope only, and Linux runs it (#3449)", () => {
    // A test file of hmux-client, as in #3381: only the nightly verification compiled it for the phone.
    const { scopes, commands } = describeScope(["hmux/crates/hmux-client/src/connection/tests.rs"]);
    expect(scopes).toContain("hmux-mobile-compat");
    const lint = commands.find(({ scope }) => scope === "hmux-mobile-compat");
    expect(lint).toMatchObject({ command: "pnpm verify:push:hmux-mobile-compat", needs: { host: null, rust: ["pinned"] } });
    const onLinux = suiteLines([lint], { platform: "linux", arch: "x64" });
    expect(onLinux).toEqual([
      "  hmux-mobile-compat       → pnpm verify:push:hmux-mobile-compat",
      `${" ".repeat(29)}needs Rust from rust-toolchain.toml`,
    ]);
    // The suite that needs a Mac names the Linux script, which runs the same lint.
    const core = commands.find(({ scope }) => scope === "hmux-core");
    expect(suiteLines([core], { platform: "linux", arch: "x64" }).join("\n")).toContain(
      "`pnpm verify:push:rust-linux` lints it here",
    );

    for (const path of ["src-tauri/src/lib.rs", "mobile/src-tauri/src/lib.rs", "src/App.tsx"]) {
      expect(describeScope([path]).scopes, path).not.toContain("hmux-mobile-compat");
      expect(describeScope([path]).commands.map(({ command }) => command), path).not.toContain(
        "pnpm verify:push:hmux-mobile-compat",
      );
    }
  });

  it("preserves the changed paths it was asked about", () => {
    const paths = ["README.md", "src/App.tsx"];
    expect(describeScope(paths).changedPaths).toEqual(paths);
  });
});
