// The Dure app root is private to the account that uses it: `ensureAppRoot`
// in cli/lib/app-control-location.mjs is the CLI's one owner of its mode, and
// every CLI path that can create the root goes through it. Each test works in
// a disposable root under the OS temp directory; nothing here touches a real
// ~/.dure.
import {
  chmodSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  realpathSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  appRootDependency,
  ensureAppRoot,
  insideWindowsFolder,
} from "../cli/lib/app-control-location.mjs";
import { recordingOutput } from "../cli/lib/browser-recording-output.mjs";
import { defaultBrowserStateOutput } from "../cli/lib/browser-state-files.mjs";
import { loadOrCreateFeedbackDeviceId } from "../cli/lib/feedback-command.mjs";
import {
  defaultHmuxDiscoveryRoot,
  loadBackendProfilesWithDefault,
  resolveHmuxToolchainIdentity,
} from "../cli/lib/local-backend.mjs";
import { migrateHome } from "../cli/lib/migrate-home.mjs";
import {
  checkpointedCursor,
  currentOrchestrationCheckpoint,
  writeCheckpoint,
} from "../cli/lib/orchestration-lifecycle.mjs";
import { dureCacheFile, writeOwnerCacheJson } from "../cli/lib/owner-cache-file.mjs";
import { installSkill } from "../cli/lib/skill-install.mjs";

const unix = process.platform !== "win32";
const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

function scratch() {
  const root = mkdtempSync(join(tmpdir(), "dure-app-root-"));
  expect(root.startsWith(tmpdir())).toBe(true);
  roots.push(root);
  return root;
}

/** A Dure root other accounts can open, as an umask of 022 leaves one. */
function openRoot() {
  const root = join(scratch(), "dure");
  mkdirSync(root);
  chmodSync(root, 0o755);
  return root;
}

const mode = (path) => statSync(path).mode & 0o777;

describe.skipIf(!unix)("ensureAppRoot", () => {
  it("creates a missing root, and the folders above it, owner-only", () => {
    const root = join(scratch(), "profiles", "dure");
    expect(ensureAppRoot(root)).toBe("created");
    expect(mode(root)).toBe(0o700);
    expect(mode(join(root, ".."))).toBe(0o700);
    expect(ensureAppRoot(root)).toBe("private");
  });

  it("makes an open root owner-only and leaves what is inside", () => {
    const root = openRoot();
    writeFileSync(join(root, "settings.json"), "{}", { mode: 0o644 });
    chmodSync(join(root, "settings.json"), 0o644);
    expect(ensureAppRoot(root)).toBe("tightened");
    expect(mode(root)).toBe(0o700);
    expect(mode(join(root, "settings.json"))).toBe(0o644);
  });

  it("leaves a linked root to its target", () => {
    const target = openRoot();
    const root = join(scratch(), ".dure");
    symlinkSync(target, root);
    expect(ensureAppRoot(root)).toBe("linked");
    expect(mode(target)).toBe(0o755);
  });

  it("refuses a root another account owns, and changes nothing", () => {
    const root = openRoot();
    const someoneElse = () => process.geteuid() + 1;
    expect(() => ensureAppRoot(root, { geteuid: someoneElse })).toThrow(
      expect.objectContaining({ code: "dure_root_foreign_owner" }),
    );
    expect(mode(root)).toBe(0o755);
  });

  it("refuses a root that is not a folder", () => {
    const root = join(scratch(), ".dure");
    writeFileSync(root, "not a folder");
    expect(() => ensureAppRoot(root)).toThrow(expect.objectContaining({ code: "dure_root_not_a_folder" }));
  });

  it("refuses a link to a folder another account owns, and changes nothing there", () => {
    // `/` belongs to root, not to whoever runs this.
    const root = join(scratch(), ".dure");
    symlinkSync("/", root);
    if (process.geteuid() !== 0) {
      expect(() => ensureAppRoot(root)).toThrow(expect.objectContaining({ code: "dure_root_foreign_owner" }));
    }
  });

  it("refuses a link another account made", () => {
    const target = openRoot();
    const root = join(scratch(), ".dure");
    symlinkSync(target, root);
    // The link is this test's; as seen by someone else, it is another account's.
    const someoneElse = () => process.geteuid() + 1;
    expect(() => ensureAppRoot(root, { geteuid: someoneElse })).toThrow(
      expect.objectContaining({ code: "dure_root_foreign_owner" }),
    );
    expect(mode(target)).toBe(0o755);
  });

  it("creates a root only in a folder no other account can change", () => {
    const open = join(scratch(), "shared");
    mkdirSync(open);
    chmodSync(open, 0o777);
    expect(() => ensureAppRoot(join(open, "a", "dure"))).toThrow(
      expect.objectContaining({ code: "dure_root_unsafe_parent" }),
    );
    expect(existsSync(join(open, "a"))).toBe(false);
    // Sticky, as /tmp is: others cannot remove or rename what this account makes there.
    chmodSync(open, 0o1777);
    expect(ensureAppRoot(join(open, "a", "dure"))).toBe("created");
    // A folder another account owns.
    const theirs = scratch();
    expect(() => ensureAppRoot(join(theirs, "dure"), { geteuid: () => process.geteuid() + 1 })).toThrow(
      expect.objectContaining({ code: "dure_root_unsafe_parent" }),
    );
    expect(existsSync(join(theirs, "dure"))).toBe(false);
  });
});

/**
 * Windows, with its programs answered here: `whoami`, `icacls` and the
 * PowerShell owner read. Each folder stands at a Windows path of its own
 * (`realpath`), in this account's profile or outside it.
 */
describe("ensureAppRoot on Windows", () => {
  const person = "S-1-5-21-1-2-3-1001";
  const another = "S-1-5-21-1-2-3-1002";
  const user = { status: 0, stdout: `"desk\\\\person","${person}"\r\n` };
  const whoami = "C:\\Windows\\System32\\whoami.exe";
  const icacls = "C:\\Windows\\System32\\icacls.exe";
  const powershell = "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe";
  const profile = "C:\\Users\\person";
  const acl = ["/inheritance:r", "/grant:r", `*${person}:(OI)(CI)F`, "*S-1-5-18:(OI)(CI)F"];
  // The owner read is kept for the process, so each test's folders are new.
  let shared = 0;
  const outside = () => `D:\\shared\\${++shared}\\dure`;
  const at = (paths) => (path) => {
    if (path === profile) return profile;
    const real = paths.get(path);
    if (real === undefined) throw Object.assign(new Error(`ENOENT: ${path}`), { code: "ENOENT" });
    return real;
  };
  const windows = (run, paths = new Map()) => ({
    platform: "win32",
    run,
    systemRoot: "C:\\Windows",
    profile,
    realpath: at(paths),
  });
  /** Answers each program; the owner read says `owner` owns what it is asked about. */
  const answering = (calls, owner = person) => (command, args, options) => {
    calls.push([command, command === powershell ? options.env.DURE_OWNER_PATH : args]);
    if (command === whoami) return user;
    if (command === powershell) return { status: 0, stdout: `${person} ${owner}` };
    return { status: 0, stdout: "" };
  };
  const never = () => {
    throw new Error("not asked");
  };

  it("compares a path with the profile as Windows does, with no prefix taken for a folder", () => {
    expect(insideWindowsFolder("C:\\Users\\me\\.dure", "C:\\Users\\me")).toBe(true);
    expect(insideWindowsFolder("c:\\users\\ME\\x\\..\\.dure", "C:\\Users\\me\\")).toBe(true);
    expect(insideWindowsFolder("\\\\?\\C:\\Users\\me\\.dure", "C:\\Users\\me")).toBe(true);
    expect(insideWindowsFolder("C:\\Users\\me", "C:\\Users\\me")).toBe(true);
    expect(insideWindowsFolder("C:\\Users\\me2\\.dure", "C:\\Users\\me")).toBe(false);
    expect(insideWindowsFolder("C:\\Users\\me\\..\\other", "C:\\Users\\me")).toBe(false);
    expect(insideWindowsFolder("D:\\Users\\me\\.dure", "C:\\Users\\me")).toBe(false);
    expect(insideWindowsFolder("\\\\server\\share\\me", "C:\\Users\\me")).toBe(false);
  });

  it("gives each folder it creates a protected ACL, inherited inside, and checks it before it takes its name", () => {
    const parent = join(scratch(), "profile");
    const root = join(parent, "dure");
    const calls = [];
    expect(ensureAppRoot(root, windows(answering(calls)))).toBe("created");
    const staged = (name) => expect.stringMatching(new RegExp(`${name}\\.dure-new-[0-9a-f]{12}$`));
    expect(calls).toEqual([
      [whoami, ["/user", "/fo", "csv", "/nh"]],
      [icacls, [staged("profile"), ...acl]],
      [powershell, staged("profile")],
      [whoami, ["/user", "/fo", "csv", "/nh"]],
      [icacls, [staged("dure"), ...acl]],
      [powershell, staged("dure")],
    ]);
    expect(readdirSync(dirname(parent))).toEqual(["profile"]);
    expect(readdirSync(parent)).toEqual(["dure"]);
  });

  it("reads the owner in PowerShell from its environment, never from the command", () => {
    const root = join(scratch(), "it's $(dure)");
    const commands = [];
    const run = (command, args, options) => {
      if (command === powershell) commands.push({ args, options });
      return answering([])(command, args, options);
    };
    ensureAppRoot(root, windows(run));
    const [{ args, options }] = commands;
    expect(args.slice(0, 4)).toEqual(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]);
    expect(args.join(" ")).not.toContain("dure)");
    expect(options.env.DURE_OWNER_PATH).toContain("it's $(dure).dure-new-");
  });

  it("refuses a staged folder something was put in, or another account took, and leaves what was put there", () => {
    const planted = join(scratch(), "dure");
    const planting = (command, args, options) => {
      if (command === icacls) writeFileSync(join(args[0], "theirs"), "");
      return answering([])(command, args, options);
    };
    expect(() => ensureAppRoot(planted, windows(planting))).toThrow(
      expect.objectContaining({ code: "dure_root_protect_failed" }),
    );
    expect(existsSync(planted)).toBe(false);
    const [left] = readdirSync(dirname(planted));
    expect(left).toMatch(/^dure\.dure-new-/);
    expect(readdirSync(join(dirname(planted), left))).toEqual(["theirs"]);

    const taken = join(scratch(), "dure");
    expect(() => ensureAppRoot(taken, windows(answering([], another)))).toThrow(
      expect.objectContaining({ code: "dure_root_protect_failed" }),
    );
    expect(readdirSync(dirname(taken))).toEqual([]);

    const unread = join(scratch(), "dure");
    const failing = (command, args, options) =>
      command === powershell ? { status: 1, stdout: "" } : answering([])(command, args, options);
    expect(() => ensureAppRoot(unread, windows(failing))).toThrow(
      expect.objectContaining({ code: "dure_root_protect_failed" }),
    );
    expect(readdirSync(dirname(unread))).toEqual([]);
  });

  it("leaves no folder when it could not protect one, and tries again next time", () => {
    const root = join(scratch(), "dure");
    const failing = (command) => (command === whoami ? user : { status: 5, stdout: "" });
    expect(() => ensureAppRoot(root, windows(failing))).toThrow(
      expect.objectContaining({ code: "dure_root_protect_failed" }),
    );
    expect(readdirSync(dirname(root))).toEqual([]);
    const calls = [];
    expect(ensureAppRoot(root, windows(answering(calls)))).toBe("created");
    expect(calls).toHaveLength(3);
  });

  it("does not read the owner of a root in this account's profile, through a junction too", () => {
    const root = openRoot();
    const paths = new Map([[root, "C:\\Users\\person\\.dure"]]);
    expect(ensureAppRoot(root, windows(never, paths))).toBe("kept");
    const link = join(scratch(), ".dure");
    symlinkSync(root, link);
    paths.set(link, "c:\\USERS\\PERSON\\AppData\\Local\\dure");
    expect(ensureAppRoot(link, windows(never, paths))).toBe("linked");
  });

  it("reads the owner of a root outside the profile once, and refuses another account's", () => {
    const root = openRoot();
    // Only begins like the profile.
    const real = "C:\\Users\\person2\\.dure";
    const paths = new Map([[root, real]]);
    const calls = [];
    expect(ensureAppRoot(root, windows(answering(calls), paths))).toBe("kept");
    expect(ensureAppRoot(root, windows(answering(calls), paths))).toBe("kept");
    expect(calls).toEqual([[powershell, real]]);

    const theirs = openRoot();
    paths.set(theirs, outside());
    expect(() => ensureAppRoot(theirs, windows(answering([], another), paths))).toThrow(
      expect.objectContaining({ code: "dure_root_foreign_owner" }),
    );
    const link = join(scratch(), ".dure");
    symlinkSync(theirs, link);
    paths.set(link, paths.get(theirs));
    expect(() => ensureAppRoot(link, windows(never, paths))).toThrow(
      expect.objectContaining({ code: "dure_root_foreign_owner" }),
    );

    for (const system of ["S-1-5-18", "S-1-5-32-544"]) {
      const kept = openRoot();
      paths.set(kept, outside());
      expect(ensureAppRoot(kept, windows(answering([], system), paths))).toBe("kept");
    }
  });

  it("refuses a root outside the profile whose owner cannot be read", () => {
    for (const answer of [{ status: 1, stdout: "" }, { status: 0, stdout: "Access is denied." }]) {
      const root = openRoot();
      const paths = new Map([[root, outside()]]);
      const failing = (command) => (command === powershell ? answer : never());
      expect(() => ensureAppRoot(root, windows(failing, paths))).toThrow(
        expect.objectContaining({ code: "dure_root_owner_unread" }),
      );
      // Once per process, a failed read too.
      expect(() => ensureAppRoot(root, windows(never, paths))).toThrow(
        expect.objectContaining({ code: "dure_root_owner_unread" }),
      );
    }
  });

  it("leaves a link to nothing, and refuses a link to a file", () => {
    const dangling = join(scratch(), ".dure");
    symlinkSync(join(dangling, "..", "gone"), dangling);
    expect(ensureAppRoot(dangling, windows(never))).toBe("linked");

    const file = join(scratch(), "file");
    writeFileSync(file, "");
    const link = join(scratch(), ".dure");
    symlinkSync(file, link);
    const paths = new Map([[link, "C:\\Users\\person\\file"]]);
    expect(() => ensureAppRoot(link, windows(never, paths))).toThrow(
      expect.objectContaining({ code: "dure_root_not_a_folder" }),
    );
  });

  it("is the row dure doctor shows", () => {
    const options = (run, paths) => ({ ...windows(run, paths) });
    const missing = join(scratch(), "dure");
    expect(appRootDependency({ DURE_HOME: missing }, options(never))).toMatchObject({
      ok: true,
      details: [{ path: missing, state: "missing" }],
    });
    const inProfile = openRoot();
    const paths = new Map([[inProfile, "C:\\Users\\person\\.dure"]]);
    expect(appRootDependency({ DURE_HOME: inProfile }, options(never, paths))).toMatchObject({
      ok: true,
      details: [{ state: "profile" }],
    });
    const mine = openRoot();
    paths.set(mine, outside());
    expect(appRootDependency({ DURE_HOME: mine }, options(answering([]), paths))).toMatchObject({
      ok: true,
      details: [{ state: "this-account" }],
    });
    const theirs = openRoot();
    paths.set(theirs, outside());
    const foreign = appRootDependency({ DURE_HOME: theirs }, options(answering([], another), paths));
    expect(foreign).toMatchObject({ ok: false, details: [{ state: "another-account" }] });
    expect(foreign.guidance).toContain("another account on this computer owns");
    const unread = openRoot();
    paths.set(unread, outside());
    const failing = () => ({ status: 1, stdout: "" });
    const row = appRootDependency({ DURE_HOME: unread }, options(failing, paths));
    expect(row).toMatchObject({ ok: false, details: [{ state: "owner-unread" }] });
    expect(row.guidance).toContain("cannot be read");
  });
});

describe.skipIf(!unix)("dure doctor's Dure folder row", () => {
  it("is fine for a private root and a missing one", () => {
    const root = join(scratch(), "dure");
    expect(appRootDependency({ DURE_HOME: root }).ok).toBe(true);
    ensureAppRoot(root);
    expect(appRootDependency({ DURE_HOME: root })).toMatchObject({ id: "app-root", ok: true });
  });

  it("says when another account owns the root, and when it cannot be read", () => {
    const root = join(scratch(), "dure");
    ensureAppRoot(root);
    const foreign = appRootDependency({ DURE_HOME: root }, { geteuid: () => process.geteuid() + 1 });
    expect(foreign).toMatchObject({ ok: false, details: [{ state: "another-account" }] });
    expect(foreign.guidance).toContain("another account on this computer owns");
    const dangling = join(scratch(), ".dure");
    symlinkSync(join(dangling, "..", "gone"), dangling);
    expect(appRootDependency({ DURE_HOME: dangling })).toMatchObject({
      ok: false,
      details: [{ path: dangling, state: "unreadable" }],
    });
  });

  it("says when a linked root's target is open to other accounts, and how to close it", () => {
    const target = openRoot();
    const root = join(scratch(), ".dure");
    symlinkSync(target, root);
    const row = appRootDependency({ DURE_HOME: root });
    const real = realpathSync(target);
    expect(row.ok).toBe(false);
    expect(row.guidance).toContain(`chmod 700 '${real}'`);
    expect(row.details).toEqual([{ path: root, target: real, mode: "755", state: "open" }]);
  });
});

/** Each CLI path that can create the root keeps it private on the way. */
describe.skipIf(!unix)("every CLI path that can create the root", () => {
  it("the local backend's home, before its own owner-only check", async () => {
    const root = openRoot();
    // No backend to start here: the home is made private on the way to it.
    await expect(
      loadBackendProfilesWithDefault({
        bootstrapMissing: true,
        environment: { DURE_HOME: root, DURE_CONTROL_PLANE_BIN: join(root, "missing"), PATH: "" },
      }),
    ).rejects.toThrow();
    expect(mode(root)).toBe(0o700);
  });

  it("the local backend's Hmux discovery root", () => {
    const root = openRoot();
    const folder = scratch();
    const executable = join(folder, "hmux");
    const runtimeExecutable = join(folder, "hmux-runtime");
    for (const file of [executable, runtimeExecutable]) {
      writeFileSync(file, "#!/bin/sh\nexit 0\n", { mode: 0o700 });
      chmodSync(file, 0o700);
    }
    resolveHmuxToolchainIdentity({ DURE_HMUX_BIN: executable, DURE_HOME: root, PATH: "" });
    expect(mode(root)).toBe(0o700);
    expect(existsSync(defaultHmuxDiscoveryRoot({ DURE_HOME: root }))).toBe(true);
  });

  it("the feedback device id", () => {
    const root = openRoot();
    loadOrCreateFeedbackDeviceId({ environment: { DURE_HOME: root } });
    expect(mode(root)).toBe(0o700);
  });

  it("the owner cache", () => {
    const root = openRoot();
    writeOwnerCacheJson(dureCacheFile({ DURE_HOME: root }, "usage", "claude"), { ok: true }, 1024);
    expect(mode(root)).toBe(0o700);
  });

  it("a skill's install receipt", () => {
    const root = openRoot();
    const home = scratch();
    mkdirSync(join(home, ".claude"));
    const bundleDir = scratch();
    mkdirSync(join(bundleDir, "widget"));
    writeFileSync(join(bundleDir, "widget", "SKILL.md"), "---\nname: widget\n---\n");
    installSkill({ name: "widget", provider: "claude", home, environment: { DURE_HOME: root }, bundleDir });
    expect(mode(root)).toBe(0o700);
    expect(mode(join(root, "skills"))).toBe(0o700);
  });

  it("the orchestration cursor checkpoint", () => {
    const root = openRoot();
    const checkpoint = currentOrchestrationCheckpoint({ DURE_HOME: root }, "endpoint-1");
    expect(checkpoint.refused).toBeUndefined();
    expect(mode(root)).toBe(0o700);
    writeCheckpoint(checkpoint, 1, "receipt-1");
    expect(checkpointedCursor(checkpoint)).toBe(1);
    expect(mode(join(root, "orchestration"))).toBe(0o700);
    // A root that cannot be made never stops a hook; writing then fails on its own.
    const notAFolder = join(scratch(), "dure");
    writeFileSync(notAFolder, "x");
    expect(() => currentOrchestrationCheckpoint({ DURE_HOME: notAFolder }, "endpoint-1")).not.toThrow();
    // A root this account cannot keep private holds no checkpoint: none is read, and writing one fails.
    const open = join(scratch(), "shared");
    mkdirSync(open);
    chmodSync(open, 0o777);
    const refused = currentOrchestrationCheckpoint({ DURE_HOME: join(open, "dure") }, "endpoint-1");
    expect(refused.refused).toBe("dure_root_unsafe_parent");
    expect(checkpointedCursor(refused)).toBe(0);
    expect(() => writeCheckpoint(refused, 1, "receipt-1")).toThrow(
      expect.objectContaining({ code: "dure_root_unsafe_parent" }),
    );
  });

  it("a browser recording's saved output", async () => {
    const root = openRoot();
    const profile = { id: "local", expected: "expected", endpoint: "endpoint" };
    await recordingOutput(profile, "resource-1", "operation-1", "clip.webm", { DURE_HOME: root }, scratch());
    expect(mode(root)).toBe(0o700);
  });

  it("a browser state's default output", async () => {
    const root = openRoot();
    await defaultBrowserStateOutput({ DURE_HOME: root }, "resource-1", false);
    expect(mode(root)).toBe(0o700);
  });

  it("migrate-home, whose renamed folder keeps the legacy one's mode", () => {
    const home = scratch();
    const legacy = join(home, ".hebbian");
    mkdirSync(legacy);
    writeFileSync(join(legacy, "agents.json"), "{}\n");
    chmodSync(legacy, 0o755);
    migrateHome(home, { apply: true });
    expect(lstatSync(join(home, ".dure")).isDirectory()).toBe(true);
    expect(mode(join(home, ".dure"))).toBe(0o700);
  });
});
