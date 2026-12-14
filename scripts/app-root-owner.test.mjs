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
import { appRootDependency, ensureAppRoot } from "../cli/lib/app-control-location.mjs";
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

describe("ensureAppRoot on Windows", () => {
  const user = { status: 0, stdout: '"desk\\\\person","S-1-5-21-1-2-3-1001"\r\n' };
  const whoami = "C:\\Windows\\System32\\whoami.exe";
  const icacls = "C:\\Windows\\System32\\icacls.exe";
  const windows = (run) => ({ platform: "win32", run, systemRoot: "C:\\Windows" });
  const granting = (calls) => (command, args) => {
    calls.push([command, args]);
    return command === whoami ? user : { status: 0, stdout: "" };
  };

  it("gives each folder it creates a protected ACL for the owner and SYSTEM before it takes its name", () => {
    const parent = join(scratch(), "profile");
    const root = join(parent, "dure");
    const calls = [];
    expect(ensureAppRoot(root, windows(granting(calls)))).toBe("created");
    const acl = ["/inheritance:r", "/grant:r", "*S-1-5-21-1-2-3-1001:(OI)(CI)F", "*S-1-5-18:(OI)(CI)F"];
    expect(calls).toEqual([
      [whoami, ["/user", "/fo", "csv", "/nh"]],
      [icacls, [expect.stringMatching(/profile\.dure-new-[0-9a-f]{12}$/), ...acl]],
      [whoami, ["/user", "/fo", "csv", "/nh"]],
      [icacls, [expect.stringMatching(/dure\.dure-new-[0-9a-f]{12}$/), ...acl]],
    ]);
    expect(readdirSync(dirname(parent))).toEqual(["profile"]);
    expect(readdirSync(parent)).toEqual(["dure"]);
  });

  it("leaves no folder when it could not protect one, and tries again next time", () => {
    const root = join(scratch(), "dure");
    const failing = (command) => (command === whoami ? user : { status: 5, stdout: "" });
    expect(() => ensureAppRoot(root, windows(failing))).toThrow(
      expect.objectContaining({ code: "dure_root_protect_failed" }),
    );
    expect(readdirSync(dirname(root))).toEqual([]);
    const calls = [];
    expect(ensureAppRoot(root, windows(granting(calls)))).toBe("created");
    expect(calls).toHaveLength(2);
  });

  it("leaves an existing root's ACL as it is", () => {
    const never = () => {
      throw new Error("not asked");
    };
    expect(ensureAppRoot(openRoot(), windows(never))).toBe("kept");
  });
});

describe.skipIf(!unix)("dure doctor's Dure folder row", () => {
  it("is fine for a private root and a missing one", () => {
    const root = join(scratch(), "dure");
    expect(appRootDependency({ DURE_HOME: root }).ok).toBe(true);
    ensureAppRoot(root);
    expect(appRootDependency({ DURE_HOME: root })).toMatchObject({ id: "app-root", ok: true });
  });

  it("says when another account owns the root, when it cannot be read, and that Windows is not checked", () => {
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
    expect(appRootDependency({ DURE_HOME: dangling }, { platform: "win32" })).toMatchObject({
      ok: true,
      details: [{ state: "not-checked" }],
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
