import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, describe, expect, test } from "vitest";
import {
  readGodFileLinesAtRevision,
  resolveArchitectureFitnessBase,
} from "./lib/architecture-fitness-base.mjs";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";

const temporaryDirectories = [];
const repositoryRoot = path.resolve(import.meta.dirname, "..");
const unsignedGitArguments = [
  "-c",
  "commit.gpgsign=false",
  "-c",
  "gpg.format=openpgp",
];

function git(root, ...args) {
  return execFileSync("git", [...unsignedGitArguments, ...args], {
    cwd: root,
    encoding: "utf8",
    env: withoutLocalGitOverrides(),
  }).trim();
}

afterEach(() => {
  for (const directory of temporaryDirectories.splice(0)) {
    fs.rmSync(directory, { force: true, recursive: true });
  }
});

function repositoryWithCommits(prefix, count) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  temporaryDirectories.push(root);
  git(root, "init", "--initial-branch=main");
  git(root, "config", "user.name", "Architecture Test");
  git(root, "config", "user.email", "architecture@example.com");
  const commits = Array.from({ length: count }, (_, index) => {
    git(root, "commit", "--allow-empty", "-m", `commit ${index}`);
    return git(root, "rev-parse", "HEAD");
  });
  return { root, commits };
}

// The environment of a contributor's shell: everything but the CI variable.
function withoutBaseVariable(extra = {}) {
  const environment = { ...withoutLocalGitOverrides(), ...extra };
  delete environment.DURE_ARCHITECTURE_BASE_SHA;
  return environment;
}

describe("architecture fitness base", () => {
  test("takes a SHA or a ref from DURE_ARCHITECTURE_BASE_SHA, and an empty one as none", () => {
    const { root, commits } = repositoryWithCommits("dure-architecture-variable-", 2);
    const [parent, head] = commits;
    const resolve = (value) =>
      resolveArchitectureFitnessBase(root, {
        ...withoutLocalGitOverrides(),
        DURE_ARCHITECTURE_BASE_SHA: value,
      });

    expect(resolve(head)).toEqual({ sha: head, from: "DURE_ARCHITECTURE_BASE_SHA" });
    expect(resolve(head.toUpperCase())).toEqual({
      sha: head,
      from: "DURE_ARCHITECTURE_BASE_SHA",
    });
    expect(resolve("HEAD~1")).toEqual({
      sha: parent,
      from: "DURE_ARCHITECTURE_BASE_SHA=HEAD~1",
    });
    for (const value of ["", "0".repeat(40)]) {
      expect(resolve(value)).toEqual({
        sha: null,
        reason: "DURE_ARCHITECTURE_BASE_SHA names no base",
      });
    }
  });

  test("refuses a DURE_ARCHITECTURE_BASE_SHA that names no commit or looks like an option", () => {
    const { root } = repositoryWithCommits("dure-architecture-refused-", 1);
    const resolve = (value) =>
      resolveArchitectureFitnessBase(root, {
        ...withoutLocalGitOverrides(),
        DURE_ARCHITECTURE_BASE_SHA: value,
      });
    for (const value of ["no-such-branch", "f".repeat(40)]) {
      expect(() => resolve(value)).toThrow(
        "architecture fitness Git failed (resolve DURE_ARCHITECTURE_BASE_SHA)",
      );
    }
    for (const value of ["--output=/tmp/x", "main two", "main\n"]) {
      expect(() => resolve(value)).toThrow(
        "DURE_ARCHITECTURE_BASE_SHA is not a commit SHA or ref",
      );
    }
  });

  test("without DURE_ARCHITECTURE_BASE_SHA, compares with where HEAD left the upstream main", () => {
    const { root, commits } = repositoryWithCommits("dure-architecture-upstream-", 2);
    const [forkPoint, movedMain] = commits;
    git(root, "reset", "--hard", forkPoint);
    git(root, "commit", "--allow-empty", "-m", "the change");
    git(root, "remote", "add", "upstream", "https://github.com/hebbianai/dure.git");
    git(root, "update-ref", "refs/remotes/upstream/main", movedMain);

    expect(resolveArchitectureFitnessBase(root, withoutBaseVariable())).toEqual({
      sha: forkPoint,
      from: "fork point of HEAD on refs/remotes/upstream/main",
    });

    const { root: alone } = repositoryWithCommits("dure-architecture-alone-", 1);
    expect(resolveArchitectureFitnessBase(alone, withoutBaseVariable())).toEqual({
      sha: null,
      reason:
        "no fetched main of a hebbianai/dure remote or of origin; set DURE_ARCHITECTURE_BASE_SHA to compare",
    });
  });

  test("reads exact base line counts without creating paths for missing files", () => {
    const root = fs.mkdtempSync(
      path.join(os.tmpdir(), "dure-architecture-base-"),
    );
    temporaryDirectories.push(root);
    git(root, "init", "--initial-branch=main");
    git(root, "config", "user.name", "Architecture Test");
    git(root, "config", "user.email", "architecture@example.com");
    git(root, "config", "commit.gpgsign", "true");
    git(root, "config", "gpg.format", "ssh");
    git(root, "config", "gpg.ssh.program", "/usr/bin/false");
    fs.mkdirSync(path.join(root, "src"));
    fs.writeFileSync(path.join(root, "src/big.ts"), "one\ntwo\n");
    fs.writeFileSync(path.join(root, "src/[literal].ts"), "one\n");
    git(root, "add", "src/big.ts", "src/[literal].ts");
    git(root, "commit", "-m", "base");
    const base = git(root, "rev-parse", "HEAD");

    expect(
      readGodFileLinesAtRevision(root, base, [
        "src/missing.ts",
        "src/[literal].ts",
        "src/big.ts",
        "src/big.ts",
      ]),
    ).toEqual({
      "src/big.ts": 3,
      "src/[literal].ts": 2,
      "src/missing.ts": 0,
    });
    expect(fs.existsSync(path.join(root, "src/missing.ts"))).toBe(false);
  });

  test("carries a god-file line count across a detected Git rename", () => {
    const root = fs.mkdtempSync(
      path.join(os.tmpdir(), "dure-architecture-rename-"),
    );
    temporaryDirectories.push(root);
    git(root, "init", "--initial-branch=main");
    git(root, "config", "user.name", "Architecture Test");
    git(root, "config", "user.email", "architecture@example.com");
    fs.mkdirSync(path.join(root, "src"));
    const lines = Array.from(
      { length: 100 },
      (_, index) => `export const v${index} = ${index};`,
    );
    fs.writeFileSync(path.join(root, "src/big.ts"), `${lines.join("\n")}\n`);
    git(root, "add", "src/big.ts");
    git(root, "commit", "-m", "base");
    const base = git(root, "rev-parse", "HEAD");

    fs.mkdirSync(path.join(root, "src/domain"));
    git(root, "mv", "src/big.ts", "src/domain/big.ts");
    fs.appendFileSync(
      path.join(root, "src/domain/big.ts"),
      "export const grew = true;\n",
    );
    git(root, "add", "src/domain/big.ts");
    git(root, "commit", "-m", "move and grow");

    expect(
      readGodFileLinesAtRevision(root, base, ["src/domain/big.ts"]),
    ).toEqual({ "src/domain/big.ts": 101 });
  });

  test("carries a god-file line count across a move that is staged, not committed", () => {
    const root = fs.mkdtempSync(
      path.join(os.tmpdir(), "dure-architecture-staged-rename-"),
    );
    temporaryDirectories.push(root);
    git(root, "init", "--initial-branch=main");
    git(root, "config", "user.name", "Architecture Test");
    git(root, "config", "user.email", "architecture@example.com");
    fs.mkdirSync(path.join(root, "scripts"));
    const lines = Array.from(
      { length: 100 },
      (_, index) => `export const v${index} = ${index};`,
    );
    fs.writeFileSync(path.join(root, "scripts/big.mjs"), `${lines.join("\n")}\n`);
    git(root, "add", "scripts/big.mjs");
    git(root, "commit", "-m", "base");
    const base = git(root, "rev-parse", "HEAD");

    fs.mkdirSync(path.join(root, "scripts/domain"));
    git(root, "mv", "scripts/big.mjs", "scripts/domain/big.mjs");

    expect(
      readGodFileLinesAtRevision(root, base, ["scripts/domain/big.mjs"]),
    ).toEqual({ "scripts/domain/big.mjs": 101 });
  });

  test("reads every god-file root and refuses paths the ratchet does not count", () => {
    const root = fs.mkdtempSync(
      path.join(os.tmpdir(), "dure-architecture-roots-"),
    );
    temporaryDirectories.push(root);
    git(root, "init", "--initial-branch=main");
    git(root, "config", "user.name", "Architecture Test");
    git(root, "config", "user.email", "architecture@example.com");
    const lines = Array.from(
      { length: 100 },
      (_, index) => `export const v${index} = ${index};`,
    );
    for (const directory of ["scripts", "cli/lib", "mobile/src"]) {
      fs.mkdirSync(path.join(root, directory), { recursive: true });
    }
    fs.writeFileSync(path.join(root, "scripts/big.mjs"), `${lines.join("\n")}\n`);
    fs.writeFileSync(path.join(root, "cli/lib/big.mjs"), "one\n");
    fs.writeFileSync(path.join(root, "mobile/src/app.ts"), "one\ntwo\n");
    git(root, "add", ".");
    git(root, "commit", "-m", "base");
    const base = git(root, "rev-parse", "HEAD");

    fs.mkdirSync(path.join(root, "scripts/lib"));
    git(root, "mv", "scripts/big.mjs", "scripts/lib/big.mjs");
    git(root, "commit", "-m", "move");

    expect(
      readGodFileLinesAtRevision(root, base, [
        "scripts/lib/big.mjs",
        "cli/lib/big.mjs",
        "mobile/src/app.ts",
      ]),
    ).toEqual({
      "cli/lib/big.mjs": 2,
      "mobile/src/app.ts": 3,
      "scripts/lib/big.mjs": 101,
    });
    for (const filename of [
      "tools/media-capture/big.mjs",
      "scripts/lib/big.test.mjs",
      "src/locales/en.ts",
      "scripts/big.sh",
    ]) {
      expect(() => readGodFileLinesAtRevision(root, base, [filename])).toThrow(
        "architecture fitness filename is unsafe",
      );
    }
  });

  test("reads line counts only at a full commit SHA, before invoking Git", () => {
    const run = () => {
      throw new Error("Git must not run");
    };
    for (const revision of ["main", "", "0".repeat(40), "a".repeat(39)]) {
      expect(() => readGodFileLinesAtRevision("/", revision, [], run)).toThrow(
        "full 40-character commit SHA",
      );
    }
  });

  // A god file one line under its legacy ceiling, committed as the base, then
  // grown by a line in the working tree.
  function grownGodFile() {
    const root = fs.mkdtempSync(
      path.join(os.tmpdir(), "dure-architecture-growth-"),
    );
    temporaryDirectories.push(root);
    git(root, "init", "--initial-branch=main");
    git(root, "config", "user.name", "Architecture Test");
    git(root, "config", "user.email", "architecture@example.com");
    fs.mkdirSync(path.join(root, "src"));
    fs.mkdirSync(path.join(root, "scripts"));
    fs.writeFileSync(
      path.join(root, "src/big.ts"),
      `${Array.from({ length: 901 }, (_, index) => `export const v${index} = ${index};`).join("\n")}\n`,
    );
    fs.writeFileSync(
      path.join(root, "scripts/architecture-fitness-baseline.json"),
      `${JSON.stringify({
        schemaVersion: 1,
        directTauriInvoke: {},
        concreteProviderBranch: {},
        concreteRuntimeBranch: {},
        godFileLines: { "src/big.ts": 903 },
      })}\n`,
    );
    git(root, "add", ".");
    git(root, "commit", "-m", "base");
    const base = git(root, "rev-parse", "HEAD");
    fs.appendFileSync(path.join(root, "src/big.ts"), "export const grew = true;\n");
    return { root, base };
  }

  function checkArchitecture(root, env) {
    return spawnSync(
      process.execPath,
      [path.join(repositoryRoot, "scripts/check-architecture-fitness.mjs")],
      { cwd: root, encoding: "utf8", env },
    );
  }

  test("the CLI rejects growth that remains below the legacy ceiling", () => {
    const { root, base } = grownGodFile();

    const result = checkArchitecture(root, {
      ...withoutLocalGitOverrides(),
      DURE_ARCHITECTURE_BASE_SHA: base,
    });

    expect(result.status).toBe(1);
    expect(result.stdout).toContain(
      `God-file growth is compared with ${base.slice(0, 12)} (DURE_ARCHITECTURE_BASE_SHA).`,
    );
    expect(result.stderr).toContain(
      "godFileGrowth: src/big.ts grew from 902 to 903 line(s)",
    );
    expect(result.stderr).not.toContain("baseline allows");
  });

  test("the CLI rejects the same growth locally once the upstream main is fetched", () => {
    const { root, base } = grownGodFile();

    const unfetched = checkArchitecture(root, withoutBaseVariable());
    expect(unfetched.stdout).toContain(
      "God-file growth is not compared: no fetched main of a hebbianai/dure remote or of origin",
    );
    expect(unfetched.stderr).not.toContain("godFileGrowth");

    git(root, "remote", "add", "upstream", "https://github.com/hebbianai/dure.git");
    git(root, "update-ref", "refs/remotes/upstream/main", base);
    const result = checkArchitecture(root, withoutBaseVariable());

    expect(result.status).toBe(1);
    expect(result.stdout).toContain(
      `God-file growth is compared with ${base.slice(0, 12)} (fork point of HEAD on refs/remotes/upstream/main).`,
    );
    expect(result.stderr).toContain(
      "godFileGrowth: src/big.ts grew from 902 to 903 line(s) in this change — move the added responsibility into its own module beside its callers (the count is one more than wc -l; see CONTRIBUTING.md#architecture-fitness)",
    );
  });
});
