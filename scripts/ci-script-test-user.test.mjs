import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, test } from "vitest";

const repositoryRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
const helper = path.join(repositoryRoot, "scripts", "ci-script-test-user.sh");
const temporaryDirectories = [];

// Runs the helper with stand-ins first on PATH: sudo only records its
// arguments, so no case here can create a user or switch to one, and id names
// the runner's user even where these tests run as the isolated one.
function runHelper(args, environment = {}) {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "ci-script-test-user-"));
  temporaryDirectories.push(directory);
  const calls = path.join(directory, "sudo-calls");
  fs.writeFileSync(
    path.join(directory, "sudo"),
    `#!/bin/sh\nprintf '%s\\n' "$@" >> '${calls}'\n`,
    { mode: 0o755 },
  );
  fs.writeFileSync(path.join(directory, "id"), "#!/bin/sh\necho runner\n", {
    mode: 0o755,
  });
  const PATH = `${directory}${path.delimiter}${process.env.PATH}`;
  const result = spawnSync("sh", [helper, ...args], {
    encoding: "utf8",
    env: { PATH, ...environment },
  });
  const sudoCalls = fs.existsSync(calls)
    ? fs.readFileSync(calls, "utf8").split("\n").slice(0, -1)
    : [];
  return { ...result, PATH, sudoCalls };
}

afterEach(() => {
  for (const directory of temporaryDirectories.splice(0)) {
    fs.rmSync(directory, { force: true, recursive: true });
  }
});

describe("isolated script test user", () => {
  test.each([["prepare"], ["run", "true"]])(
    "refuses %s outside GitHub Actions without calling sudo",
    (action, ...command) => {
      const result = runHelper([action, ...command]);

      expect(result.status).toBe(1);
      expect(result.stderr).toBe(
        `ci script test user: ${action} may run only inside GitHub Actions\n`,
      );
      expect(result.sudoCalls).toEqual([]);
    },
  );

  test.each([
    [["run"], "run needs a command"],
    [["prepare", "extra"], "prepare takes no arguments"],
    [[], "usage: ci-script-test-user.sh prepare | run COMMAND [ARGUMENT...]"],
  ])("refuses %j without calling sudo", (args, message) => {
    const result = runHelper(args, { GITHUB_ACTIONS: "true" });

    expect(result.status).toBe(1);
    expect(result.stderr).toBe(`ci script test user: ${message}\n`);
    expect(result.sudoCalls).toEqual([]);
  });

  test.each(["provision-as-user", "run-as-user"])(
    "refuses %s as any user but the isolated one",
    (action) => {
      const result = runHelper([action, "true"]);

      expect(result.status).toBe(1);
      expect(result.stderr).toBe(
        `ci script test user: ${action} runs only as dure-source-checks\n`,
      );
    },
  );

  test("hands the command and its arguments unchanged to the user's copy", () => {
    const result = runHelper(
      ["run", "corepack", "pnpm", "exec", "vitest", "run", "a file.test.mjs"],
      { GITHUB_ACTIONS: "true" },
    );

    expect(result.status, result.stderr).toBe(0);
    // sudo resets the environment; only the runner's PATH and CI pass on.
    expect(result.sudoCalls).toEqual([
      "--user=dure-source-checks",
      "--set-home",
      "env",
      `PATH=${result.PATH}`,
      "CI=true",
      "sh",
      "/home/dure-source-checks/source/scripts/ci-script-test-user.sh",
      "run-as-user",
      "corepack",
      "pnpm",
      "exec",
      "vitest",
      "run",
      "a file.test.mjs",
    ]);
  });
});
