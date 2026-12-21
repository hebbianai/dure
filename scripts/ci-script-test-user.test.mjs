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
  test.each(["root", "queue-test-", "queue-test-0", "queue-test-2-root", "queue-test-2/root"])("refuses invalid sudo target %s before running anything", (user) => {
    const result = runHelper(["prepare"], { GITHUB_ACTIONS: "true", DURE_CI_TEST_USER: user });
    expect(result.status).toBe(1);
    expect(result.sudoCalls).toEqual([]);
  });

  test.each([2, 5, 8, 12])("uses paired unprivileged account %s on a queue runner", (number) => {
    const user = `queue-test-${number}`;
    const result = runHelper(["run", "true"], { GITHUB_ACTIONS: "true", DURE_CI_TEST_USER: user });
    expect(result.status).toBe(0);
    expect(result.sudoCalls).toEqual([
      `--user=${user}`, "--set-home", "env", `PATH=${result.PATH}`, "CI=true",
      `DURE_CI_TEST_USER=${user}`, "sh", `/home/${user}/source/scripts/ci-script-test-user.sh`,
      "run-as-user", "true",
    ]);
  });

  test.each([["prepare"], ["run", "true"], ["run-fresh", "true"], ["settle"]])(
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
    [["run-fresh"], "run-fresh needs a command"],
    [["prepare", "extra"], "prepare takes no arguments"],
    [["settle", "extra"], "settle takes no arguments"],
    [[], "usage: ci-script-test-user.sh prepare | run COMMAND [ARGUMENT...] | run-fresh COMMAND [ARGUMENT...] | settle"],
  ])("refuses %j without calling sudo", (args, message) => {
    const result = runHelper(args, { GITHUB_ACTIONS: "true" });

    expect(result.status).toBe(1);
    expect(result.stderr).toBe(`ci script test user: ${message}\n`);
    expect(result.sudoCalls).toEqual([]);
  });

  test.each(["provision-as-user", "run-as-user", "run-fresh-as-user"])(
    "refuses %s as any user but the isolated one",
    (action) => {
      const result = runHelper([action, "true"]);

      expect(result.status).toBe(1);
      expect(result.stderr).toBe(
        `ci script test user: ${action} runs only as dure-source-checks\n`,
      );
    },
  );

  test.each(["run", "run-fresh"])("hands the command of %s and its arguments unchanged to the user's copy", (action) => {
    const result = runHelper(
      [action, "corepack", "pnpm", "exec", "vitest", "run", "a file.test.mjs"],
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
      "DURE_CI_TEST_USER=dure-source-checks",
      "sh",
      "/home/dure-source-checks/source/scripts/ci-script-test-user.sh",
      `${action}-as-user`,
      "corepack",
      "pnpm",
      "exec",
      "vitest",
      "run",
      "a file.test.mjs",
    ]);
  });

  // The helper's own lines, with stand-ins for the system commands and with a
  // folder of this test as the user's repository copy.
  function runAsUser(args, { ps = "exit 1", sudo = "exit 0", environment = {} } = {}) {
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), "ci-script-test-user-"));
    temporaryDirectories.push(directory);
    const home = path.join(directory, "home");
    const repository = path.join(directory, "source");
    for (const folder of [home, repository]) fs.mkdirSync(folder);
    const source = fs.readFileSync(helper, "utf8");
    const copy = source.replace("repository=/home/$user/source", `repository='${repository}'`);
    expect(copy).not.toBe(source);
    fs.writeFileSync(path.join(directory, "helper.sh"), copy);
    const command = (name, body) => fs.writeFileSync(path.join(directory, name), `#!/bin/sh\n${body}\n`, { mode: 0o755 });
    command("id", "echo dure-source-checks");
    command("rustup", "echo '1.97.1-x86_64-unknown-linux-gnu (overridden)'");
    command("ps", ps);
    command("sudo", `echo "$@" >> '${directory}/sudo-calls'\n${sudo}`);
    command("sleep", "exit 0");
    const result = spawnSync("sh", [path.join(directory, "helper.sh"), ...args], {
      encoding: "utf8",
      env: { PATH: `${directory}${path.delimiter}${process.env.PATH}`, HOME: home, GITHUB_ACTIONS: "true", ...environment },
    });
    const calls = path.join(directory, "sudo-calls");
    return { ...result, home, directory, repository, sudoCalls: fs.existsSync(calls) ? fs.readFileSync(calls, "utf8").trim().split("\n") : [] };
  }

  test("gives every fresh run an empty home and empty temporary files, and keeps the tools", () => {
    const print = 'echo "$HOME|$TMPDIR|$CARGO_HOME|$RUSTUP_HOME|$COREPACK_HOME|$RUSTUP_TOOLCHAIN|$(pwd)"; ls -A "$HOME" "$TMPDIR" | grep -v ":$" | grep -c . || true';
    const result = runAsUser(["run-fresh-as-user", "sh", "-c", print]);
    expect(result.status, result.stderr).toBe(0);
    const [line, entries] = result.stdout.trim().split("\n");
    const [home, temporary, cargo, rustup, corepack, toolchain, where] = line.split("|");
    temporaryDirectories.push(temporary);
    expect(home.startsWith(`${result.home}/home.`)).toBe(true);
    // Sockets below it have at most 107 characters in all.
    expect(temporary).toMatch(/^\/tmp\/t\.\w{6}$/);
    expect([cargo, rustup, corepack]).toEqual([".cargo", ".rustup", ".cache/node/corepack"].map((name) => path.join(result.home, name)));
    expect(toolchain).toBe("1.97.1-x86_64-unknown-linux-gnu");
    expect(fs.realpathSync(where)).toBe(fs.realpathSync(result.repository));
    expect(entries).toBe("0");
  });

  // sudo hands on the runner's XDG_CONFIG_HOME, which this user can't read.
  test.each(["run-as-user", "run-fresh-as-user"])("%s leaves out the runner's configuration folder", (action) => {
    const result = runAsUser([action, "sh", "-c", 'echo "${XDG_CONFIG_HOME-unset}"'], {
      environment: { XDG_CONFIG_HOME: "/home/runner/.config" },
    });
    expect(result.status, result.stderr).toBe(0);
    expect(result.stdout).toBe("unset\n");
  });

  test("ends nothing when nothing is left", () => {
    expect(runAsUser(["settle"])).toMatchObject({ status: 0, stdout: "", sudoCalls: [] });
  });

  test("names and ends what is left, and fails when it stays", () => {
    const gone = runAsUser(["settle"], {
      ps: 'test ! -e "$(dirname "$0")/ended" || exit 1\necho "  42 node leaked.mjs"',
      sudo: 'touch "$(dirname "$0")/ended"',
    });
    expect(gone).toMatchObject({ status: 0, stdout: "Ended what the test left running:\n  42 node leaked.mjs\n" });
    expect(gone.sudoCalls).toEqual(["--user=dure-source-checks pkill -KILL -u dure-source-checks"]);
    const stays = runAsUser(["settle"], { ps: 'echo "  42 node leaked.mjs"' });
    expect(stays).toMatchObject({ status: 1, stderr: "ci script test user: could not end it\n" });
    expect(stays.sudoCalls).toHaveLength(10);
  });
});
