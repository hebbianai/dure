import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, describe, expect, it } from "vitest";
import { annotation, failedTests, fileCommand, groupSummary, minutesFor, runFile, runGroup } from "./ci-script-test-group.mjs";
import { SCRIPT_TEST_GROUPS } from "./lib/script-test-projects.mjs";

const group = "app deploy";
const [first, second] = SCRIPT_TEST_GROUPS[group];
const vitestOutput = [
  "\u001b[31m FAIL \u001b[39m  scripts-process  scripts/run-dev-app.test.mjs > the owner > admits one launch",
  "AssertionError: expected 1 to be 2",
  " FAIL  scripts-process  scripts/run-dev-app.test.mjs > the owner > admits one launch",
].join("\n");

async function run(results, options = {}) {
  const calls = [];
  const logged = [];
  const reported = [];
  let clock = 0;
  const outcome = await runGroup({
    group,
    now: () => (clock += 5_000),
    log: (line) => logged.push(line),
    run: async ({ command, limitMs }) => {
      calls.push([command.at(-1), limitMs / 60_000]);
      return { expired: false, cleaned: true, output: "", ...results[calls.length - 1] };
    },
    report: (soFar) => reported.push(soFar.length),
    ...options,
  });
  return { outcome, calls, logged, reported };
}

describe("a file of a group", () => {
  it("runs by itself, in an empty home", () => {
    expect(fileCommand("scripts/run-dev-app.test.mjs").join(" ")).toBe(
      "sh scripts/ci-script-test-user.sh run-fresh corepack pnpm exec vitest run --project scripts-process scripts/run-dev-app.test.mjs",
    );
    expect(fileCommand("scripts/dure-cli-ls.test.mjs").join(" ")).toBe(
      "sh scripts/ci-script-test-user.sh run-fresh corepack pnpm exec vitest run --project scripts-deadline scripts/dure-cli-ls.test.mjs",
    );
    expect(fileCommand("cli/lib/provider-launch-selection.test.mjs").join(" ")).toBe(
      "sh scripts/ci-script-test-user.sh run-fresh node --test cli/lib/provider-launch-selection.test.mjs",
    );
    expect([minutesFor("scripts/dure-cli-ls.test.mjs"), minutesFor("scripts/run-dev-app.test.mjs")]).toEqual([5, 10]);
  });

  // `clean` ends the test user's processes there; here a file says that it ran.
  const script = (text, options) => {
    const written = [];
    let cleaned = 0;
    const started = Date.now();
    return runFile({
      command: ["sh", "-c", text],
      limitMs: 10_000,
      clean: () => {
        cleaned += 1;
        return true;
      },
      outputMs: 200,
      write: (part) => written.push(part),
      ...options,
    }).then((result) => ({ ...result, cleaned: [result.cleaned, cleaned], shown: written.join(""), took: Date.now() - started }));
  };

  it("gives its exit status and all its output", async () => {
    expect(await script("echo one; echo two >&2; exit 3")).toMatchObject({ status: 3, expired: false, cleaned: [true, 1] });
    const { output, shown } = await script("echo one; echo two >&2");
    expect(output.split("\n").toSorted()).toEqual(["", "one", "two"]);
    expect(shown).toBe(output);
    expect((await script("kill -9 $$")).status).toBe(137);
  });

  it("ends what is left when its time is up, and is never called passed then", async () => {
    // The test ends only the process it started, by the ID that this one prints.
    const printed = [];
    const result = await script("trap '' TERM; echo $$; exec sleep 30", {
      limitMs: 1_000,
      write: (text) => printed.push(text),
      clean: () => {
        const pid = Number(printed.join("").trim());
        expect(pid).toBeGreaterThan(1);
        try {
          process.kill(pid, "SIGKILL");
        } catch {}
        return true;
      },
    });
    expect(result).toMatchObject({ status: 124, expired: true });
    expect(result.took).toBeLessThan(8_000);
  });

  it("doesn't wait for a process that the test left with its output open", async () => {
    const result = await script("sleep 4 & echo done");
    expect(result).toMatchObject({ status: 0, output: "done\n" });
    expect(result.took).toBeLessThan(3_500);
  });

  it("says when something could not be ended", async () => {
    expect((await script("true", { clean: () => false })).cleaned[0]).toBe(false);
  });
});

describe("a group", () => {
  it("runs its files in order, goes on after a failure, and reports after each", async () => {
    const { outcome, calls, logged, reported } = await run([{ status: 1, output: vitestOutput }, { status: 0 }]);
    expect(calls).toEqual([[first, 10], [second, 10]]);
    expect(reported).toEqual([1, 2]);
    expect(outcome).toEqual([
      { path: first, status: 1, expired: false, seconds: 5, failed: ["the owner > admits one launch"] },
      { path: second, status: 0, expired: false, seconds: 5, failed: [] },
    ]);
    expect(logged).toEqual([
      `::group::${first}`,
      "::endgroup::",
      `::error file=${first},title=Script test failed::${first} failed (exit 1)%0Athe owner > admits one launch`,
      `::group::${second}`,
      "::endgroup::",
    ]);
  });

  it("stops when it can't end what a file left running, because the next one would not be alone", async () => {
    await expect(run([{ status: 0, cleaned: false }])).rejects.toThrow(`could not end what ${first} left running`);
  });

  it("needs nothing but Node, because the job installs no dependency for it", () => {
    const folder = mkdtempSync(join(tmpdir(), "dure-script-group-"));
    afterAll(() => rmSync(folder, { recursive: true, force: true }));
    const scripts = dirname(fileURLToPath(import.meta.url));
    for (const path of ["ci-script-test-group.mjs", "lib/script-test-projects.mjs"]) {
      mkdirSync(dirname(join(folder, path)), { recursive: true });
      cpSync(resolve(scripts, path), join(folder, path));
    }
    const result = spawnSync(process.execPath, [join(folder, "ci-script-test-group.mjs")], { encoding: "utf8", cwd: folder });
    expect(result.stderr).toBe("Usage: node scripts/ci-script-test-group.mjs <group>\n");
  });

  it("refuses an unknown group", async () => {
    await expect(runGroup({ group: "other" })).rejects.toThrow(/unknown group "other"; one of frontend authority, /);
  });
});

describe("what a failed group says", () => {
  it("names each failed file and test first, then every file with its time", () => {
    const summary = groupSummary(group, [
      { path: first, status: 1, seconds: 41.4, failed: ["a | b"] },
      { path: second, status: 124, expired: true, seconds: 600, failed: [] },
    ]);
    expect(summary).toBe(
      [
        `### Script checks (${group})`,
        "",
        `- **\`${first}\`** failed (exit 1)`,
        "  - a | b",
        `- **\`${second}\`** no result after 10 minutes`,
        "",
        "To run them again, rerun this job: it has only this group.",
        "",
        "| File | Result | Time |",
        "| --- | --- | --- |",
        `| \`${first}\` | failed (exit 1) | 41 s |`,
        `| \`${second}\` | no result after 10 minutes | 600 s |`,
        "",
      ].join("\n"),
    );
    expect(groupSummary(group, [{ path: first, status: 0, seconds: 2, failed: [] }])).not.toContain("rerun");
  });

  it("keeps an annotation on one line", () => {
    expect(annotation({ path: first, status: 1, failed: ["100%\r\nsure"] })).toBe(
      `::error file=${first},title=Script test failed::${first} failed (exit 1)%0A100%25%0D%0Asure`,
    );
  });

  it("reads failed tests from vitest and from node:test", () => {
    expect(failedTests(vitestOutput)).toEqual(["the owner > admits one launch"]);
    expect(failedTests("ok 1 - fine\nnot ok 2 - sends nothing twice\n    not ok 1 - nested\n")).toEqual(["sends nothing twice", "nested"]);
    expect(failedTests("✔ fine (1.2ms)\n✖ sends nothing twice (3.4ms)\n")).toEqual(["sends nothing twice"]);
    expect(failedTests("no tests ran")).toEqual([]);
  });
});
