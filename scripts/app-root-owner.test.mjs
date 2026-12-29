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
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, sep } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  APP_ROOT_REFUSALS,
  requireClosedHome,
  appRootDependency,
  ensureAppRoot,
  insideWindowsFolder,
  ownsEntry,
} from "../cli/lib/app-control-location.mjs";
import { commandReadsHome } from "../cli/lib/home-check.mjs";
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
  // Without the link macOS has on the way to its temporary folder.
  const folder = realpathSync(tmpdir());
  const root = mkdtempSync(join(folder, "dure-app-root-"));
  expect(root.startsWith(folder)).toBe(true);
  roots.push(root);
  return root;
}

/** A Dure root other accounts can open, as an umask of 022 leaves one. */
function openRoot() {
  const root = join(scratch(), "dure");
  mkdirSync(root);
  if (unix) chmodSync(root, 0o755);
  return root;
}

const mode = (path) => statSync(path).mode & 0o777;

it("refuses a root that is not a folder", () => {
  const root = join(scratch(), ".dure");
  writeFileSync(root, "not a folder");
  expect(() => ensureAppRoot(root)).toThrow(expect.objectContaining({ code: "dure_root_not_a_folder" }));
});

describe.skipIf(!unix)("ensureAppRoot (Unix modes and uids)", () => {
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
 * PowerShell read of a folder's security. Each folder stands at a Windows
 * path of its own (`realpath`), in this account's profile or outside it.
 */
describe("ensureAppRoot on Windows", () => {
  const person = "S-1-5-21-1-2-3-1001";
  const another = "S-1-5-21-1-2-3-1002";
  const system = "S-1-5-18";
  const administrators = "S-1-5-32-544";
  const user = { status: 0, stdout: `"desk\\\\person","${person}"\r\n` };
  const whoami = "C:\\Windows\\System32\\whoami.exe";
  const icacls = "C:\\Windows\\System32\\icacls.exe";
  const powershell = "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe";
  const profile = "C:\\Users\\person";
  const acl = ["/inheritance:r", "/grant:r", `*${person}:(OI)(CI)F`, "*S-1-5-18:(OI)(CI)F"];
  const full = 0x1f01ff;
  const privateRules = [
    { sid: person, allow: true, rights: full },
    { sid: system, allow: true, rights: full },
  ];
  /** What the PowerShell read prints: a line for the folder, then one per entry. */
  const security = ({ owner = person, isProtected = true, rules = privateRules } = {}) => ({
    status: 0,
    stdout: [
      `${person} ${owner} ${isProtected ? "True" : "False"}`,
      ...rules.map(({ sid, allow, rights }) => `${sid} ${allow ? "Allow" : "Deny"} ${rights | 0}`),
    ].join("\r\n"),
  });
  // A read is kept for the process, so each test's folders are new.
  let shared = 0;
  const outside = () => `D:\\shared\\${++shared}\\dure`;
  /** Real paths: a folder given here, and what is inside it, stand at its Windows path. */
  const at = (paths) => (path) => {
    if (path === profile) return profile;
    for (const [given, real] of paths) {
      if (path === given) return real;
      if (path.startsWith(`${given}${sep}`)) {
        return `${real}\\${path.slice(given.length + 1).replaceAll(sep, "\\")}`;
      }
    }
    throw Object.assign(new Error(`ENOENT: ${path}`), { code: "ENOENT" });
  };
  const windows = (run, paths = new Map()) => ({
    platform: "win32",
    run,
    systemRoot: "C:\\Windows",
    profile,
    realpath: at(paths),
  });
  /** Answers each program; the PowerShell read answers `read`. */
  const answering = (calls, read = security()) => (command, args, options) => {
    calls.push([command, command === powershell ? options.env.DURE_OWNER_PATH : args]);
    if (command === whoami) return user;
    if (command === powershell) return read;
    return { status: 0, stdout: "" };
  };
  const never = () => {
    throw new Error("not asked");
  };
  const refused = (code) => expect.objectContaining({ code });

  it("compares a path with the profile as Windows does, with no prefix taken for a folder", () => {
    expect(insideWindowsFolder("C:\\Users\\me\\.dure", "C:\\Users\\me")).toBe(true);
    expect(insideWindowsFolder("c:\\users\\ME\\x\\..\\.dure", "C:\\Users\\me\\")).toBe(true);
    expect(insideWindowsFolder("\\\\?\\C:\\Users\\me\\.dure", "C:\\Users\\me")).toBe(true);
    expect(insideWindowsFolder("C:\\Users\\me", "C:\\Users\\me")).toBe(true);
    expect(insideWindowsFolder("C:\\Users\\ÉLODIE\\.dure", "C:\\Users\\élodie")).toBe(true);
    expect(insideWindowsFolder("\\\\?\\UNC\\server\\share\\me\\x", "\\\\server\\share\\me")).toBe(true);
    expect(insideWindowsFolder("C:\\Users\\me2\\.dure", "C:\\Users\\me")).toBe(false);
    expect(insideWindowsFolder("C:\\Users\\me\\..\\other", "C:\\Users\\me")).toBe(false);
    expect(insideWindowsFolder("D:\\Users\\me\\.dure", "C:\\Users\\me")).toBe(false);
    expect(insideWindowsFolder("\\\\server\\share\\me", "C:\\Users\\me")).toBe(false);
    expect(insideWindowsFolder("C:\\Users\\strasse\\.dure", "C:\\Users\\straße")).toBe(false);
    // Without a drive or a share a path is outside, whatever the current folder.
    expect(insideWindowsFolder("\\\\?\\Volume{0a1b2c3d}\\.dure", "C:\\Users\\me")).toBe(false);
    expect(insideWindowsFolder(".dure", "C:\\Users\\me")).toBe(false);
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
      [icacls, [staged("profile"), "/setowner", `*${person}`]],
      [powershell, staged("profile")],
      [whoami, ["/user", "/fo", "csv", "/nh"]],
      [icacls, [staged("dure"), ...acl]],
      [icacls, [staged("dure"), "/setowner", `*${person}`]],
      [powershell, staged("dure")],
    ]);
    expect(readdirSync(dirname(parent))).toEqual(["profile"]);
    expect(readdirSync(parent)).toEqual(["dure"]);
  });

  it("does not read a folder it creates in this account's profile", () => {
    const folder = scratch();
    const calls = [];
    const paths = new Map([[folder, "C:\\Users\\person\\AppData"]]);
    expect(ensureAppRoot(join(folder, "dure"), windows(answering(calls), paths))).toBe("created");
    expect(calls.map(([command]) => command)).toEqual([whoami, icacls, icacls]);
  });

  it("reads a folder's security in PowerShell from its environment, never from the command", () => {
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
    expect(options.timeout).toBeGreaterThan(0);
  });

  it("refuses a staged folder another account changed, and leaves what was put there", () => {
    const planted = join(scratch(), "dure");
    const planting = (command, args, options) => {
      if (command === icacls) writeFileSync(join(args[0], "theirs"), "");
      return answering([])(command, args, options);
    };
    expect(() => ensureAppRoot(planted, windows(planting))).toThrow(refused("dure_root_foreign_owner"));
    expect(existsSync(planted)).toBe(false);
    const [left] = readdirSync(dirname(planted));
    expect(left).toMatch(/^dure\.dure-new-/);
    expect(readdirSync(join(dirname(planted), left))).toEqual(["theirs"]);

    const changed = [
      security({ owner: another }),
      security({ owner: system }),
      security({ isProtected: false }),
      security({ rules: [...privateRules, { sid: "S-1-1-0", allow: true, rights: 0x1200a9 }] }),
    ];
    for (const read of changed) {
      const root = join(scratch(), "dure");
      expect(() => ensureAppRoot(root, windows(answering([], read)))).toThrow(refused("dure_root_foreign_owner"));
      expect(readdirSync(dirname(root))).toEqual([]);
    }
    const unread = join(scratch(), "dure");
    expect(() => ensureAppRoot(unread, windows(answering([], { status: 1, stdout: "" })))).toThrow(
      refused("dure_root_owner_unread"),
    );
    expect(readdirSync(dirname(unread))).toEqual([]);
  });

  it("makes each way it fails to keep a root private a refusal: no checkpoint is kept there", () => {
    for (const code of ["dure_root_foreign_owner", "dure_root_open", "dure_root_owner_unread", "dure_root_protect_failed"]) {
      expect(APP_ROOT_REFUSALS.has(code)).toBe(true);
    }
  });

  it("leaves no folder when it could not protect one, and tries again next time", () => {
    const root = join(scratch(), "dure");
    const failing = (command) => (command === whoami ? user : { status: 5, stdout: "" });
    expect(() => ensureAppRoot(root, windows(failing))).toThrow(refused("dure_root_protect_failed"));
    expect(readdirSync(dirname(root))).toEqual([]);
    const keepsOwner = (command, args) =>
      command === whoami ? user : { status: args.includes("/setowner") ? 5 : 0, stdout: "" };
    expect(() => ensureAppRoot(root, windows(keepsOwner))).toThrow(refused("dure_root_protect_failed"));
    expect(readdirSync(dirname(root))).toEqual([]);
    const calls = [];
    expect(ensureAppRoot(root, windows(answering(calls)))).toBe("created");
    expect(calls).toHaveLength(4);
  });

  it("does not read the owner of a root in this account's profile, through a junction too", () => {
    const root = openRoot();
    const paths = new Map([[root, "C:\\Users\\person\\.dure"]]);
    expect(ensureAppRoot(root, windows(never, paths))).toBe("kept");
    const link = join(scratch(), ".dure");
    symlinkSync(root, link, unix ? undefined : "junction");
    paths.set(link, "c:\\USERS\\PERSON\\AppData\\Local\\dure").set(dirname(link), profile);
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
    expect(() => ensureAppRoot(theirs, windows(answering([], security({ owner: another })), paths))).toThrow(
      refused("dure_root_foreign_owner"),
    );
    const link = join(scratch(), ".dure");
    symlinkSync(theirs, link, unix ? undefined : "junction");
    paths.set(link, paths.get(theirs)).set(dirname(link), profile);
    expect(() => ensureAppRoot(link, windows(never, paths))).toThrow(refused("dure_root_foreign_owner"));

    // What an elevated process makes on Windows Server.
    const elevated = openRoot();
    paths.set(elevated, outside());
    expect(ensureAppRoot(elevated, windows(answering([], security({ owner: administrators })), paths))).toBe(
      "kept",
    );
    const systems = openRoot();
    paths.set(systems, outside());
    expect(() => ensureAppRoot(systems, windows(answering([], security({ owner: system })), paths))).toThrow(
      refused("dure_root_foreign_owner"),
    );
  });

  it("reads the owner through the path itself when Windows cannot name its real path", () => {
    const root = openRoot();
    const calls = [];
    expect(() => ensureAppRoot(root, windows(answering(calls, security({ owner: another }))))).toThrow(
      refused("dure_root_foreign_owner"),
    );
    expect(calls).toEqual([[powershell, root]]);
  });

  it("refuses a root outside the profile whose owner cannot be read, and reads it again next time", () => {
    const failures = [{ status: 1, stdout: "" }, { status: 0, stdout: "Access is denied." }, security({ owner: "x" })];
    for (const failure of failures) {
      const root = openRoot();
      const paths = new Map([[root, outside()]]);
      expect(() => ensureAppRoot(root, windows(answering([], failure), paths))).toThrow(
        refused("dure_root_owner_unread"),
      );
      expect(ensureAppRoot(root, windows(answering([]), paths))).toBe("kept");
    }
  });

  it("refuses a link outside the profile, whatever it leads to", () => {
    const root = openRoot();
    const link = join(scratch(), "dure");
    symlinkSync(root, link, unix ? undefined : "junction");
    const paths = new Map([[root, "C:\\Users\\person\\.dure"], [link, "C:\\Users\\person\\.dure"], [dirname(link), "D:\\shared"]]);
    expect(() => ensureAppRoot(link, windows(never, paths))).toThrow(refused("dure_root_open"));
    expect(() => requireClosedHome({ DURE_HOME: link }, windows(never, paths))).toThrow("is a link outside your profile");
    expect(appRootDependency({ DURE_HOME: link }, windows(never, paths))).toMatchObject({
      ok: false,
      guidance: expect.stringContaining("use the folder it leads to"),
      details: [{ path: link, state: "open" }],
    });
    // Also one that leads nowhere yet, and one on the way to the home.
    rmSync(root, { recursive: true });
    expect(() => ensureAppRoot(link, windows(never, paths))).toThrow("is a link outside your profile");
    const shared = join(scratch(), "shared");
    const mine = openRoot();
    symlinkSync(dirname(mine), shared, unix ? undefined : "junction");
    const home = join(shared, "dure");
    const way = new Map([[home, "C:\\Users\\person\\dure"], [shared, profile], [dirname(shared), "D:\\"]]);
    for (const root of [home, join(shared, "missing")]) {
      expect(() => ensureAppRoot(root, windows(never, way))).toThrow(`${shared} is a link outside your profile`);
      expect(() => requireClosedHome({ DURE_HOME: root }, windows(never, way))).toThrow("dure_root_open");
    }
    // Or one that this account's own link leads through.
    const own = join(scratch(), ".dure");
    symlinkSync(home, own, unix ? undefined : "junction");
    way.set(own, "C:\\Users\\person\\dure").set(dirname(own), profile);
    expect(() => ensureAppRoot(own, windows(never, way))).toThrow(`${shared} is a link outside your profile`);
  });

  it("leaves a link to nothing, and refuses a link to a file", () => {
    const dangling = join(scratch(), ".dure");
    symlinkSync(join(dangling, "..", "gone"), dangling, unix ? undefined : "junction");
    const options = windows(never, new Map([[dirname(dangling), profile]]));
    // Windows names no real path for it.
    const realpath = (path) => options.realpath(path === dangling ? "" : path);
    expect(ensureAppRoot(dangling, { ...options, realpath })).toBe("linked");

    const file = join(scratch(), "file");
    writeFileSync(file, "");
    const link = join(scratch(), ".dure");
    symlinkSync(file, link, unix ? undefined : "junction");
    const paths = new Map([[dirname(link), profile]]);
    expect(() => ensureAppRoot(link, windows(never, paths))).toThrow(refused("dure_root_not_a_folder"));
    paths.set(link, "C:\\Users\\person\\file");
    expect(() => ensureAppRoot(link, windows(never, paths))).toThrow(refused("dure_root_not_a_folder"));
  });

  it("reports a resolved junction that cannot be opened as a directory", () => {
    // Model Windows resolving the name but returning ENOENT on stat of a
    // junction to a file. Unix can follow a link directly to the file.
    const link = join(scratch(), ".dure");
    symlinkSync(join(scratch(), "not-a-directory"), link, unix ? undefined : "junction");
    const paths = new Map([[link, "C:\\Users\\person\\file"], [dirname(link), profile]]);
    expect(() => ensureAppRoot(link, windows(never, paths))).toThrow(refused("dure_root_not_a_folder"));
  });

  it.each([
    ["read data", 0x1], ["write data", 0x2], ["append data", 0x4], ["write extended attributes", 0x10],
    ["delete children", 0x40], ["write attributes", 0x100], ["delete", 0x1_0000], ["change the list", 0x4_0000],
    ["take the folder", 0x8_0000], ["do everything", 0x1000_0000], ["write", 0x4000_0000], ["read", 0x8000_0000],
  ])("refuses a root another account may %s in", (_, rights) => {
    const root = openRoot();
    const read = security({ rules: [...privateRules, { sid: another, allow: true, rights }] });
    expect(() => ensureAppRoot(root, windows(answering([], read), new Map([[root, outside()]]))))
      .toThrow(refused("dure_root_open"));
  });

  it("requires the current user's file owner SID before removing a staging name", () => {
    const path = join(scratch(), "record");
    writeFileSync(path, "whole");
    const file = statSync(path, { bigint: true });
    for (const owner of [another, administrators, person]) {
      const run = (command, args, options) => {
        expect(command).toBe(powershell);
        expect(args.at(-1)).toContain("[System.IO.File]::GetAccessControl");
        expect(options.env.DURE_OWNER_PATH).toBe(path);
        return security({ owner });
      };
      expect(ownsEntry(path, file, windows(run))).toBe(owner === person);
    }
    expect(ownsEntry(path, file, windows(() => ({ status: 1 })))).toBe(false);
  });

  it("checks a home before a program reads there, once, and makes nothing", () => {
    const missing = join(scratch(), "dure");
    requireClosedHome({ DURE_HOME: missing }, windows(never));
    expect(existsSync(missing)).toBe(false);

    const inProfile = openRoot();
    const mine = openRoot();
    const open = openRoot();
    const theirs = openRoot();
    const paths = new Map([[inProfile, "C:\\Users\\person\\.dure"], [mine, outside()], [open, outside()], [theirs, outside()]]);
    requireClosedHome({ DURE_HOME: inProfile }, windows(never, paths));

    const calls = [];
    requireClosedHome({ DURE_HOME: mine }, windows(answering(calls), paths));
    requireClosedHome({ DURE_HOME: mine }, windows(answering(calls), paths));
    expect(calls).toHaveLength(1);
    // Another folder at that path is read again.
    renameSync(mine, `${mine}-before`);
    mkdirSync(mine);
    requireClosedHome({ DURE_HOME: mine }, windows(answering(calls), paths));
    expect(calls).toHaveLength(2);

    const everyone = security({ rules: [...privateRules, { sid: "S-1-1-0", allow: true, rights: 0x1200a9 }] });
    for (const name of ["DURE_HOME", "DURE_ORCHESTRATION_HOME"]) {
      const environment = { DURE_HOME: inProfile, [name]: open };
      expect(() => requireClosedHome(environment, windows(answering([], everyone), paths))).toThrow(refused("dure_root_open"));
    }
    expect(() => requireClosedHome({ DURE_HOME: theirs }, windows(answering([], security({ owner: another })), paths)))
      .toThrow(refused("dure_root_foreign_owner"));
    requireClosedHome({ DURE_HOME: open }, { ...windows(never, paths), platform: "linux" });
  });

  it("is the row dure doctor shows: the owner, then who else the ACL lets in", () => {
    const missing = join(scratch(), "dure");
    expect(appRootDependency({ DURE_HOME: missing }, windows(never))).toMatchObject({
      ok: true,
      details: [{ path: missing, state: "missing" }],
    });
    const inProfile = openRoot();
    const paths = new Map([[inProfile, "C:\\Users\\person\\.dure"]]);
    expect(appRootDependency({ DURE_HOME: inProfile }, windows(answering([]), paths))).toMatchObject({
      ok: true,
      details: [{ state: "profile" }],
    });
    // What Dure keeps in it is refused then.
    const theirsInProfile = openRoot();
    paths.set(theirsInProfile, "C:\\Users\\person\\theirs");
    expect(appRootDependency({ DURE_HOME: theirsInProfile }, windows(answering([], security({ owner: another })), paths)))
      .toMatchObject({ ok: false, details: [{ state: "another-account" }] });
    const mine = openRoot();
    paths.set(mine, outside());
    expect(appRootDependency({ DURE_HOME: mine }, windows(answering([]), paths))).toMatchObject({
      ok: true,
      details: [{ state: "this-account" }],
    });
    const theirs = openRoot();
    paths.set(theirs, outside());
    const foreign = appRootDependency(
      { DURE_HOME: theirs },
      windows(answering([], security({ owner: another })), paths),
    );
    expect(foreign).toMatchObject({ ok: false, details: [{ state: "another-account" }] });
    expect(foreign.guidance).toContain("another account on this computer owns");

    // Inherited from C:\ as Windows sets it: Users read, Authenticated Users change.
    const open = openRoot();
    const openPath = outside();
    paths.set(open, openPath);
    const rules = [
      { sid: administrators, allow: true, rights: full },
      { sid: system, allow: true, rights: full },
      { sid: "S-1-5-32-545", allow: true, rights: 0x1200a9 },
      { sid: "S-1-5-11", allow: true, rights: 0x1301bf },
      { sid: "S-1-3-0", allow: true, rights: 0x10000000 },
      { sid: another, allow: false, rights: full },
    ];
    const readsOpen = windows(answering([], security({ owner: administrators, isProtected: false, rules })), paths);
    const row = appRootDependency({ DURE_HOME: open }, readsOpen);
    expect(row).toMatchObject({
      ok: false,
      details: [{ state: "open", openTo: ["S-1-5-32-545", "S-1-5-11"] }],
    });
    expect(row.guidance).toBe(
      `other accounts on this computer can open ${openPath} (Users, Authenticated Users); run: ` +
        `icacls "${openPath}" /inheritance:r /grant:r "*${person}:(OI)(CI)F" "*S-1-5-18:(OI)(CI)F" ` +
        "/remove:g *S-1-5-32-545 *S-1-5-11",
    );
    // No command works in it before that.
    expect(() => ensureAppRoot(open, readsOpen)).toThrow(
      expect.objectContaining({ code: "dure_root_open", message: `dure_root_open: ${row.guidance}` }),
    );

    // In the profile another program may let its accounts read, not write.
    const readable = openRoot();
    paths.set(readable, "C:\\Users\\person\\.dure");
    const granting = (rights) => {
      const rules = [...privateRules, { sid: another, allow: true, rights }];
      return windows(answering([], security({ isProtected: false, rules })), paths);
    };
    expect(appRootDependency({ DURE_HOME: readable }, granting(0x1200a9)).ok).toBe(true);
    const changeable = openRoot();
    paths.set(changeable, "C:\\Users\\person\\.dure");
    expect(appRootDependency({ DURE_HOME: changeable }, granting(0x1301bf)))
      .toMatchObject({ ok: false, details: [{ state: "open", openTo: [another] }] });

    // Closing a folder leaves what is in it whose it was.
    writeFileSync(join(open, "backend-profiles.json"), "{}");
    const used = `other accounts on this computer can open ${openPath} (Users, Authenticated Users) and may have ` +
      "changed what is in it; use a folder in your profile, or a new one";
    expect(appRootDependency({ DURE_HOME: open }, readsOpen).guidance).toBe(used);
    expect(() => ensureAppRoot(open, readsOpen)).toThrow(`dure_root_open: ${used}`);
    // The other home a program reads is looked at too, and named by its variable.
    expect(appRootDependency({ DURE_HOME: missing, DURE_ORCHESTRATION_HOME: open }, readsOpen).guidance).toBe(used);
    expect(foreign.guidance).toContain("point DURE_HOME at");
    const orchestration = { DURE_HOME: missing, DURE_ORCHESTRATION_HOME: theirs };
    expect(appRootDependency(orchestration, windows(never, paths)).guidance).toContain("point DURE_ORCHESTRATION_HOME at");

    const file = join(scratch(), "dure");
    writeFileSync(file, "");
    expect(appRootDependency({ DURE_HOME: file }, windows(never))).toMatchObject({
      ok: false,
      guidance: `${file} is not a folder`,
    });

    const unread = openRoot();
    paths.set(unread, outside());
    const failing = () => ({ status: 1, stdout: "" });
    const unreadRow = appRootDependency({ DURE_HOME: unread }, windows(failing, paths));
    expect(unreadRow).toMatchObject({ ok: false, details: [{ state: "owner-unread" }] });
    expect(unreadRow.guidance).toContain("cannot be read");
  });
});

describe.skipIf(!unix)("dure doctor's Dure folder row (Unix modes and uids)", () => {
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

describe("the commands that read a Dure home", () => {
  it("are all but the few that read nothing there, whatever else is written behind them", () => {
    const none = [[], ["--help"], ["-h", "ls"], ["help"], ["version"], ["--version", "--json"], ["doctor", "--json"],
      ["lead", "brief", "1"], ["lead", "labels"], ["help", "lead"],
      ["skills", "get", "dure"], ["checkpoint", "done"], ["comment", "--hook-json"]];
    for (const words of none) expect(commandReadsHome(words), words.join(" ")).toBe(false);
    const reading = [["ls"], ["ls", "--help"], ["perf", "report", "--help"], ["goal", "put", "A", "--objective", "--help"],
      ["help", "client"], ["doctor", "--apply", "migrate-home"], ["skills", "list"], ["--json", "version"]];
    for (const words of reading) expect(commandReadsHome(words), words.join(" ")).toBe(true);
  });
});

/** Each CLI path that can create the root keeps it private on the way. */
describe.skipIf(!unix)("every CLI path that can create the root (Unix modes and uids)", () => {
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
