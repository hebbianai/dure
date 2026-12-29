import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { endProgramsIn, leaveHere, whatGoes } from "../cli/lib/backend-leave-here.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

const RELEASE = ".local/share/hebbian-ide-cli/versions/1.0.0+a/bin/node.exe";
const CLAUDE = ".dure/runtimes/claude-code/sdk/claude.exe";
const TERMINALS = ".local/share/hmux/versions/1.0.0+a/bin/hmux-runtime.exe";

const SCRIPT = "versions/1.0.0+a/bin/lib/backend-leave-here.mjs";
const APPS_COPY = `AppData/Local/Programs/Dure/resources/dure-cli/${SCRIPT}`;

function computer() {
  const home = mkdtempSync(join(tmpdir(), "dure-leave-"));
  roots.push(home);
  const at = (path) => join(home, path);
  const file = (path, content = "") => {
    mkdirSync(dirname(at(path)), { recursive: true });
    writeFileSync(at(path), content);
  };
  for (const path of [
    RELEASE, TERMINALS, ".local/share/hebbian-ide-cli/bin/dure.exe", ".local/share/hebbian-ide-cli/launcher/dure.mjs",
    CLAUDE, ".dure/managed-claude-settings.json", ".dure/cursor-plugins/dure/plugin.json",
    ".gemini/extensions/dure-lifecycle-v1/a.json", "AppData/Local/hebbian-ide-cli/cli-verification/a.json",
    ".dure/agents.json", ".dure/backend/application-state.sqlite3", ".local/share/other/file", APPS_COPY,
  ]) file(path);
  symlinkSync(at(".local/share/hebbian-ide-cli/versions/1.0.0+a"), at(".local/share/hebbian-ide-cli/current"), "junction");
  const leave = (options = {}) =>
    leaveHere({
      home, dureHome: at(".dure"),
      environment: { LOCALAPPDATA: at("AppData/Local"), DURE_HOME: at(".dure") }, endPrograms: () => {},
      script: at(APPS_COPY), ...options,
    });
  return { at, file, home, leave, there: (path) => existsSync(at(path)) };
}

describe("the clean-up that Dure's uninstaller on Windows runs", () => {
  it("takes the stable command off PATH before deleting its receipt even beside a development channel", async () => {
    const { file, home, leave, there } = computer();
    const receipt = ".local/share/hebbian-ide-cli/bin/.windows-cli-path";
    file(receipt, "added");
    file(".local/share/hebbian-ide-cli/channels/dev/keep");
    const calls = [];
    const failed = await leave({ removeFromPath: (profile) => {
      calls.push([profile, there(receipt)]);
      throw new Error("Path changed");
    } });
    expect(calls).toEqual([[home, true]]);
    expect(failed).toEqual([{ what: "the user PATH", why: "Path changed" }]);
    expect(there(receipt)).toBe(false);
    expect(there(".local/share/hebbian-ide-cli/channels/dev/keep")).toBe(true);
  });

  it("removes Dure's programs and entries, and leaves what the person made", async () => {
    const { at, file, leave, there } = computer();
    const mine = { type: "command", command: "mine" };
    const dures = {
      type: "command",
      command: `'${at(".local/share/hebbian-ide-cli/current/bin/node.exe")}' '${at(".claude/dure/orchestration/orchestration-lifecycle.mjs")}' --event session_start`,
    };
    file(".claude/settings.json", JSON.stringify({ theme: "light", hooks: { SessionStart: [{ matcher: "", hooks: [dures] }, { matcher: "", hooks: [mine] }] } }));

    expect(await leave()).toEqual([]);

    for (const gone of [
      ".local/share/hebbian-ide-cli", ".local/share/hmux", ".dure/runtimes", ".dure/managed-claude-settings.json",
      ".dure/cursor-plugins", ".gemini/extensions/dure-lifecycle-v1", "AppData/Local/hebbian-ide-cli",
    ]) expect(there(gone), gone).toBe(false);
    for (const kept of [".dure/agents.json", ".dure/backend/application-state.sqlite3", ".local/share/other/file"]) {
      expect(there(kept), kept).toBe(true);
    }
    expect(JSON.parse(readFileSync(at(".claude/settings.json"), "utf8"))).toEqual({
      theme: "light", hooks: { SessionStart: [{ matcher: "", hooks: [mine] }] },
    });
  });

  it.each([
    ["the installed dure", `.local/share/hebbian-ide-cli/${SCRIPT}`],
    ["the installed dure through its link", `.local/share/hebbian-ide-cli/current/bin/lib/backend-leave-here.mjs`],
    ["a development build's", `.local/share/hebbian-ide-cli/channels/dev/${SCRIPT}`],
    ["a copy in Dure's home that lies as the app's does", `.dure/resources/dure-cli/${SCRIPT}`],
    ["a checkout", "code/dure/cli/lib/backend-leave-here.mjs"],
  ])("refuses to run from %s, before it changes anything", async (_, copy) => {
    const { at, file, home, leave } = computer();
    file(copy);
    file(".claude/settings.json", JSON.stringify({ hooks: {} }));
    const all = () => readdirSync(home, { recursive: true }).sort();
    const before = all();
    const refused = () => { throw new Error("no step may run"); };
    await expect(leave({ script: at(copy), endPrograms: refused, request: refused })).rejects.toThrow("Nothing was changed");
    expect(all()).toEqual(before);
  });

  it("the command says so and ends with an error", { skip: process.platform !== "win32" }, async () => {
    const { runBackendLeaveHereCommand } = await import("../cli/lib/backend-leave-here.mjs");
    const fail = (message) => { throw new Error(message); };
    await expect(runBackendLeaveHereCommand({ rest: ["leave-here"] }, { fail })).rejects.toThrow("Nothing was changed");
  });

  // On Windows a development launch installs no `dure` and leaves only the second.
  it.each([
    ".local/share/hebbian-ide-cli/channels/dev/versions/1.0.0+b/bin/node.exe", ".dure/channels/dev-main-a1b2c3d4/agents.json",
  ])("leaves a development build what it uses, known by %s", async (other) => {
    const { file, home, leave, there } = computer();
    file(other);
    const extension = ".gemini/extensions/dure-lifecycle-v2/gemini-extension.json";
    file(extension);
    let ended;
    const request = () => { throw new Error("its backend must not be asked to stop"); };
    expect(await leave({ endPrograms: (folders) => { ended = folders; }, request })).toEqual([]);
    for (const kept of [other, TERMINALS, CLAUDE]) expect(there(kept), kept).toBe(true);
    expect(there(RELEASE)).toBe(false);
    expect(there(extension)).toBe(true);
    expect(ended).toEqual(whatGoes({ home, dureHome: join(home, ".dure") }).programs);
    expect(ended.some((folder) => folder.includes("hmux") || folder.includes("channels"))).toBe(false);
  });

  it("removes Dure's Windows extension from Qwen Code and keeps neighboring extensions", async () => {
    const { file, leave, there } = computer();
    const extension = ".qwen/extensions/dure-lifecycle-windows-v1";
    const other = ".qwen/extensions/other/hooks/hooks.json";
    file(`${extension}/hooks/hooks.json`, "{}");
    file(other, "{}");
    expect(await leave()).toEqual([]);
    expect(there(extension)).toBe(false);
    expect(there(other)).toBe(true);
  });

  it("leaves a folder of the person's whose name begins like one of Dure's files", async () => {
    const { file, leave, there } = computer();
    file(".dure/managed-clients/invoice.txt");
    file(".dure/.command-bridges-v2-0123456789abcdef/ssh");
    expect(await leave()).toEqual([]);
    expect(there(".dure/managed-clients/invoice.txt")).toBe(true);
    expect(there(".dure/.command-bridges-v2-0123456789abcdef")).toBe(false);
  });

  it("goes on after a step that fails, and says which one it was", async () => {
    const { leave, there } = computer();
    const failed = await leave({ endPrograms: () => { throw new Error("no answer"); } });
    expect(failed).toEqual([{ what: "the programs that still run", why: "no answer" }]);
    expect(there(RELEASE)).toBe(false);
  });

  it.skipIf(process.platform !== "win32")("ends the programs in a folder, and no other of the same name", async () => {
    const { spawn } = await import("node:child_process");
    const { copyFileSync } = await import("node:fs");
    const { at } = computer();
    const start = (folder) => {
      mkdirSync(at(folder), { recursive: true });
      copyFileSync(process.execPath, at(`${folder}/node.exe`));
      const child = spawn(at(`${folder}/node.exe`), ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" });
      return { child, ended: new Promise((done) => child.once("exit", done)) };
    };
    const dures = start("programs/dure"), others = start("programs/dure-of-somebody-else");
    try {
      endProgramsIn([at("programs/dure")]);
      await dures.ended;
      expect(others.child.exitCode).toBe(null);
    } finally {
      others.child.kill();
      await others.ended;
    }
  }, 40_000);
});
