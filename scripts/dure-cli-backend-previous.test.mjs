import { chmodSync, existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  formatEndPrevious,
  runBackendEndPreviousCommand,
  runBackendPreviousCommand,
} from "../cli/lib/backend-previous.mjs";
import { BACKEND_COMMANDS_HELP } from "../cli/lib/server-help-sections.mjs";
import { selectLauncherVersion, writeLauncherVersion } from "./lib/dure-cli-launcher-test-fixture.mjs";

const TOKEN = "macos-proc-unique-v3:42:1765670400:12";
const HUNG = {
  schemaVersion: 1, state: "hung", generation: "local-v1-old", release: "0.2.140", processId: 4242,
  startedAtMs: 1_765_670_400_000, executable: "/opt/dure/bin/dure-control-plane",
  checks: ["process", "owner", "executable", "start", "lock"].map((check) => ({ check, ok: true })),
  process: TOKEN,
};
let root;
let exitCode;

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), "dure-backend-previous-"));
  exitCode = process.exitCode;
  process.exitCode = undefined;
});
afterEach(() => {
  process.exitCode = exitCode;
  rmSync(root, { recursive: true, force: true });
});

/** Runs `command` over a control plane that records its arguments, prints
 * `answer` and exits with `status`. */
async function run(command, rest, answer, { json = false, status = 0, stages = [], cliScriptPath = join(root, "dure.mjs"), environment = {} } = {}) {
  const executable = join(dirname(cliScriptPath), "dure-control-plane");
  writeFileSync(join(root, "answer"), typeof answer === "string" ? answer : JSON.stringify(answer));
  writeFileSync(executable, `#!/bin/sh
printf '%s\\n' "$@" > '${join(root, "arguments")}'
${stages.map((stage) => `echo '${JSON.stringify({ schemaVersion: 1, stage })}' >&2`).join("\n")}
cat '${join(root, "answer")}'
[ ${status} = 0 ] || echo "dure-control-plane: it broke" >&2
exit ${status}
`);
  chmodSync(executable, 0o700);
  const said = { out: "", err: "" };
  process.exitCode = undefined;
  await command({ rest, json }, {
    cliScriptPath,
    environment: { ...process.env, DURE_HOME: root, DURE_ORCHESTRATION_HOME: "", DURE_CONTROL_PLANE_BIN: "", ...environment },
    fail: (message) => { throw new Error(message); },
    stdout: { write: (text) => { said.out += text; } },
    stderr: { write: (text) => { said.err += text; } },
  });
  return { ...said, code: process.exitCode ?? 0, asked: readFileSync(join(root, "arguments"), "utf8").trim().split("\n") };
}

describe("dure backend previous", () => {
  it("shows the older backend, and the command that ends exactly that process", async () => {
    const { out, code, asked } = await run(runBackendPreviousCommand, ["previous"], HUNG);
    expect(asked).toEqual(["previous-backend", "--home", root]);
    expect(code).toBe(0);
    expect(out).toBe(`An older Dure backend is still running.
  release: Dure 0.2.140
  process: 4242
  started: 2025-12-14T00:00:00.000Z
  program: /opt/dure/bin/dure-control-plane
It doesn't answer, so the current backend can't take over.
If the person at this computer wants it ended, this ends that process only. Agents in terminals
keep running; a Chat reply it was still running stops. It is asked once more first, for up to 32 s:
  dure backend end-previous --process ${TOKEN}
`);
    expect(JSON.parse((await run(runBackendPreviousCommand, ["previous"], HUNG, { json: true })).out)).toEqual({
      ...HUNG, apiVersion: "dure.backend-previous/v1", kind: "dure.backend.previous",
    });
  });

  it("offers no second end while one is under way", async () => {
    const { out } = await run(runBackendPreviousCommand, ["previous"], { ...HUNG, beingEnded: true });
    expect(out).toContain("The app or another terminal is already ending it");
    expect(out).not.toContain("end-previous");
  });

  // After a failed server update the installed `dure` is the older one again.
  it("names its own full path in every command while an older release is installed", async () => {
    const executable = join(root, "hmux");
    writeFileSync(executable, "#!/bin/sh\nexit 0\n", { mode: 0o755 });
    const installRoot = join(root, "cli");
    const updated = writeLauncherVersion({ buildId: "0.1.5+new", packageVersion: "0.1.5", executable, installRoot });
    const installed = writeLauncherVersion({ buildId: "0.1.4+old", executable, installRoot });
    selectLauncherVersion({ commandDirectory: join(root, "bin"), installRoot, versionRoot: installed.versionRoot });
    const environment = { HOME: root, DURE_APP_CHANNEL: "stable" };
    const there = { cliScriptPath: updated.scriptPath, environment };
    const dure = `'${join(dirname(updated.scriptPath), "dure")}'`;
    const again = "To finish the update, run it again from your own computer.";
    const restart = "If it stays, restarting this computer ends it.\n";
    const end = (answer) => run(runBackendEndPreviousCommand, ["end-previous", "--process", TOKEN], answer, there);

    expect((await run(runBackendPreviousCommand, ["previous"], HUNG, there)).out)
      .toContain(`\n  ${dure} backend end-previous --process ${TOKEN}\n`);
    expect((await end({ outcome: "refused", reason: "changed" })).out).toContain(`\`${dure} backend previous\` shows it.`);
    expect((await end({ outcome: "ended", release: "0.2.146", signal: "SIGKILL" })).out)
      .toBe(`Ended the older backend (Dure 0.2.146) with SIGKILL. ${again}\n`);
    // Activating from here would leave the older `dure` beside a newer backend.
    expect((await run(runBackendPreviousCommand, ["previous"], { ...HUNG, state: "answers" }, there)).out).toContain(`It answers. ${again} ${restart}`);
    expect((await end({ outcome: "refused", reason: "answers" })).out).toBe(`The older backend answers. ${again} ${restart}`);

    // A Session from before an update keeps its older CLI, and `dure` is newer.
    selectLauncherVersion({ commandDirectory: join(root, "bin"), installRoot, versionRoot: updated.versionRoot });
    expect((await run(runBackendPreviousCommand, ["previous"], HUNG, { cliScriptPath: installed.scriptPath, environment })).out)
      .toContain(`\n  dure backend end-previous --process ${TOKEN}\n`);
  });

  it("leaves the rest to the new backend once that is in its place", async () => {
    const stops = "The new one keeps asking it to stop, and takes over by itself once it has. If it stays, restarting this computer ends it.";
    expect((await run(runBackendPreviousCommand, ["previous"], { ...HUNG, state: "answers", switched: true })).out)
      .toContain(`It answers. ${stops}`);
    expect(formatEndPrevious({ outcome: "refused", reason: "answers", switched: true })).toBe(`The older backend answers. ${stops}`);
    expect(formatEndPrevious({ outcome: "ended", release: "0.2.146", signal: "SIGTERM", switched: true }))
      .toBe("Ended the older backend (Dure 0.2.146) with SIGTERM. The new one takes over by itself.");
  });

  it("names the check that failed, and offers no end", async () => {
    const { process: _process, ...unverified } = { ...HUNG, state: "unverified",
      checks: [{ check: "process", ok: true }, { check: "start", ok: false, recorded: "1000", found: "5000" }] };
    const { out } = await run(runBackendPreviousCommand, ["previous"], unverified);
    expect(out).toContain("Dure can't confirm it's the same process: its start time doesn't match.");
    expect(out).toContain("  start: recorded 1000, found 5000");
    expect(out).toContain("If it stays, restarting this computer ends it.");
    expect(out).not.toContain("end-previous");
  });

  it("leaves one that answers, or none at all, to the activation", async () => {
    const answers = (await run(runBackendPreviousCommand, ["previous"], { ...HUNG, state: "answers" })).out;
    // One that refuses each stop answers too, and nothing else ends that.
    expect(answers).toContain("`dure backend activate` stops it the usual way. If it stays, restarting this computer ends it.");
    expect(answers).not.toContain("end-previous");
    const unreachable = (await run(runBackendPreviousCommand, ["previous"], { ...HUNG, state: "unreachable" })).out;
    expect(unreachable).toContain("this shell can't reach its socket");
    expect(unreachable).toContain("outside any sandbox. If it stays, restarting this computer ends it.");
    expect(unreachable).not.toContain("end-previous");
    expect((await run(runBackendPreviousCommand, ["previous"], { schemaVersion: 1, state: "none", checks: [] })).out)
      .toBe("No older backend is in the way.\n");
  });

  it("reports a control plane that fails or answers something else", async () => {
    const failed = await run(runBackendPreviousCommand, ["previous"], "", { status: 1 });
    expect(failed).toMatchObject({ code: 2, out: "" });
    expect(failed.err).toContain("dure-control-plane: it broke");
    const unreadable = await run(runBackendPreviousCommand, ["previous"], "not json", { json: true });
    expect(unreadable.code).toBe(2);
    expect(JSON.parse(unreadable.out).error.code).toBe("backend_previous_failed");
  });
});

describe("dure backend end-previous", () => {
  const end = (answer, options) => run(runBackendEndPreviousCommand, ["end-previous", "--process", TOKEN], answer, options);

  it("ends only the process it is given", async () => {
    const { out, code, asked } = await end({ outcome: "ended", release: "0.2.140", signal: "SIGKILL" });
    expect(asked).toEqual(["end-previous-backend", "--home", root, "--process", TOKEN]);
    expect(code).toBe(0);
    expect(out).toContain("Ended the older backend (Dure 0.2.140) with SIGKILL.");

    rmSync(join(root, "arguments"));
    await expect(run(runBackendEndPreviousCommand, ["end-previous", "--process"], {}))
      .rejects.toThrow("--process needs the token from dure backend previous.");
    for (const rest of [["end-previous"], ["end-previous", "--process", "4242"],
      ["end-previous", "--process", TOKEN, "--force"]]) {
      await expect(run(runBackendEndPreviousCommand, rest, {})).rejects.toThrow("Usage: dure backend end-previous");
    }
    expect(existsSync(join(root, "arguments"))).toBe(false);
  });

  it("says each stage while it lasts, in words or as a line the app reads", async () => {
    const ended = { outcome: "ended", release: "0.2.140", signal: "SIGTERM" };
    const said = await end(ended, { stages: ["asking", "ending"] });
    expect(said.err).toBe("Asking the older backend once more, for up to 32 s…\nEnding it…\n");
    const read = await end(ended, { json: true, stages: ["asking", "ending"] });
    expect(read.err.trim().split("\n").map((line) => JSON.parse(line))).toEqual(["asking", "ending"].map((stage) => ({
      schemaVersion: 1, kind: "dure.backend.end_previous.progress", stage,
    })));
    expect(JSON.parse(read.out)).toMatchObject(ended);
    // A failure names what went wrong, not the stage it got to.
    const failed = await end("", { status: 1, stages: ["asking"] });
    expect(failed.code).toBe(2);
    expect(failed.err).toContain("could not be read: dure-control-plane: it broke");
  });

  it("exits 1 and says why when nothing was ended", async () => {
    for (const reason of ["none", "starting", "ending", "answers", "unreachable", "unverified", "changed"]) {
      const { out, code } = await end({ outcome: "refused", reason });
      expect(code, reason).toBe(1);
      expect(out.trim(), reason).not.toBe("Nothing was ended.");
    }
    expect((await end({ outcome: "refused", reason: "ending" })).out)
      .toContain("The app or another terminal is already ending it");
    expect((await end({ outcome: "stillRunning" })).code).toBe(1);
    expect(formatEndPrevious({ outcome: "refused", reason: "answers", signal: "SIGTERM" }))
      .toContain("It was sent SIGTERM before that.");
  });

  // The Dure lead's condition: no agent runs it unasked.
  it("is named by no listing, guide, doc or MCP tool", () => {
    expect(BACKEND_COMMANDS_HELP).not.toMatch(/previous/);
    const named = [];
    for (const folder of ["cli/skills", "orchestration", "docs/public", "cli/lib"]) {
      const base = new URL(`../${folder}/`, import.meta.url);
      for (const name of readdirSync(base, { recursive: true, encoding: "utf8" })) {
        if (!/\.(md|mdx|json|mjs|rs)$/.test(name) || name.includes("node_modules")) continue;
        if (/(?<!back)end-previous/.test(readFileSync(new URL(name, base), "utf8"))) named.push(`${folder}/${name}`);
      }
    }
    // Its unlisted help row, and the command itself.
    expect(named.sort()).toEqual(["cli/lib/backend-commands-help.mjs", "cli/lib/backend-previous.mjs"]);
  });
});
