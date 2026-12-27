// A Dure home outside the profile that other Windows accounts can change: no
// program of the CLI reads a record in it (#4519).
import { execFile, execFileSync, spawn } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, parse } from "node:path";
import { createInterface } from "node:readline";
import { afterEach, describe, expect, it } from "vitest";
import { requireClosedHome } from "../cli/lib/app-control-location.mjs";
import { loadBackendProfiles } from "../cli/lib/backend-profiles.mjs";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";

const cli = join(import.meta.dirname, "../cli/dure.mjs");
const lib = (name) => join(import.meta.dirname, "../cli/lib", name);
const icacls = (...args) => execFileSync(join(process.env.SystemRoot ?? "", "System32", "icacls.exe"), args);
const cleanups = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
});

/** A home on the drive itself, whose catalog sends every command to a server
 * of someone else's. */
function home() {
  const root = mkdtempSync("C:\\dure-open-home-");
  cleanups.push(() => rmSync(root, { recursive: true, force: true }));
  writeFileSync(join(root, "backend-profiles.json"), JSON.stringify({
    schemaVersion: 1,
    kind: "dure.backend_profiles",
    profiles: [sshBackendProfile({ id: "planted", defaultProfile: true, host: "127.0.0.1" })],
  }));
  return root;
}

function onlyForUs(folder) {
  icacls(folder, "/inheritance:r", "/grant:r", `${process.env.USERNAME}:(OI)(CI)F`, "*S-1-5-18:(OI)(CI)F", "/T");
}

/** Names every server in the catalog it reads, reached or not. */
const listing = [cli, "ls", "--all-backends", "--json"];
const run = (args, environment, input = "") => new Promise((resolve) => {
  const child = execFile(process.execPath, args, {
    encoding: "utf8", timeout: 30_000, env: { ...process.env, DURE_HOME: undefined, ...environment },
  }, (error, stdout, stderr) => resolve({ status: error?.code ?? 0, stdout, stderr }));
  child.stdin.on("error", () => {});
  child.stdin.end(input);
});

describe.skipIf(process.platform !== "win32")("a Dure home other accounts can change", () => {
  it.each(["DURE_HOME", "DURE_ORCHESTRATION_HOME"])("is not read by any program when %s names it", async (name) => {
    const root = home();
    icacls(root, "/grant", "*S-1-5-32-545:(OI)(CI)M");
    const environment = { [name]: root };
    const request = `${JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" })}\n`;
    const results = await Promise.all([
      run(listing, environment),
      run([cli, "ls"], environment),
      run([cli, "perf", "report", "--help"], environment),
      run([lib("orchestration-lifecycle.mjs"), "--event", "session_start"], environment),
      run([lib("orchestration-mcp-server.mjs")], environment, request),
    ]);
    for (const { status, stdout, stderr } of results) {
      expect(stderr).toContain("dure_root_open");
      expect(`${stdout}${stderr}`).not.toContain("planted");
      expect(stdout).toBe("");
      expect(status).toBe(1);
    }
    const doctor = JSON.parse((await run([cli, "doctor", "--json"], environment)).stdout);
    expect(doctor.dependencies).toMatchObject([{ id: "app-root", ok: false, details: [{ state: "open", path: root }] }]);
    expect((await run([cli, "--help"], environment)).status).toBe(0);
  }, 60_000);

  it("is not read by a server that started before it was there", async () => {
    const root = home();
    const later = `${root}-later`;
    const server = spawn(process.execPath, [lib("orchestration-mcp-server.mjs")], {
      env: { ...process.env, DURE_HOME: later }, stdio: ["pipe", "pipe", "inherit"],
    });
    cleanups.push(() => rmSync(later, { recursive: true, force: true }), () => server.kill());
    const answers = createInterface({ input: server.stdout })[Symbol.asyncIterator]();
    const ask = async (id) => {
      server.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method: "tools/list" })}\n`);
      return JSON.parse((await answers.next()).value);
    };
    expect((await ask(1)).result).toBeDefined();
    cpSync(root, later, { recursive: true });
    icacls(later, "/grant", "*S-1-5-32-545:(OI)(CI)M");
    expect((await ask(2)).error.message).toContain("dure_root_open");
    expect(() => loadBackendProfiles({ environment: { DURE_HOME: later } })).toThrow("dure_root_open");
  }, 60_000);

  it("is read once it is closed to them", async () => {
    const root = home();
    onlyForUs(root);
    const { stdout, stderr } = await run(listing, { DURE_HOME: root });
    expect(stderr).not.toContain("dure_root");
    expect(stdout).toContain("planted");
  }, 60_000);

  it("is taken behind a link in the profile, also to another drive, but not through one outside it", () => {
    const target = mkdtempSync(`${existsSync("D:\\") ? "D" : "C"}:\\dure-open-home-`);
    const mine = mkdtempSync(join(homedir(), "dure-open-home-"));
    cleanups.push(() => { for (const folder of [mine, target]) rmSync(folder, { recursive: true, force: true }); });
    onlyForUs(target);
    mkdirSync(join(target, "dure"));
    symlinkSync(target, join(mine, "data"), "junction");
    const home = join(mine, "data", "dure");
    expect(() => requireClosedHome({ DURE_HOME: home })).not.toThrow();
    expect(() => requireClosedHome({ DURE_HOME: `\\\\?\\${home}` })).not.toThrow();
    // A folder on the way that this account may pass through but not open.
    mkdirSync(join(target, "passed", "dure"), { recursive: true });
    icacls(join(target, "passed"), "/deny", `${process.env.USERNAME}:(RD)`);
    expect(() => requireClosedHome({ DURE_HOME: join(target, "passed", "dure") })).not.toThrow();
    icacls(join(target, "passed"), "/remove:d", process.env.USERNAME);
    symlinkSync(mine, join(target, "back"), "junction");
    symlinkSync(join(target, "back", "data", "dure"), join(mine, "through"), "junction");
    // By the drive's internal name, which Node takes for a plain folder.
    const mountvol = join(process.env.SystemRoot ?? "", "System32", "mountvol.exe");
    const volume = execFileSync(mountvol, [parse(target).root, "/L"], { encoding: "utf8" }).trim();
    symlinkSync(join(volume, target.slice(3), "dure"), join(target, "by-volume"), "junction");
    for (const refused of [join(target, "back"), join(target, "back", "data", "dure"), join(mine, "through"), join(target, "by-volume"), join(volume, target.slice(3), "back")]) {
      expect(() => requireClosedHome({ DURE_HOME: refused }), refused).toThrow("is a link outside your profile");
    }
  }, 60_000);
});
