import { spawnSync } from "node:child_process";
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
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HOST_RELEASES_SCRIPT, parseInstalledReleases } from "../cli/lib/backend-remove-host.mjs";
import { releaseCleanupLines } from "../cli/lib/backend-releases-command.mjs";
import {
  holdInstalledReleases,
  installedReleaseStore,
  listInstalledReleases,
  releasesRun,
  removeReleasesWithBackend,
  removeUnusedReleases,
} from "../cli/lib/installed-releases.mjs";
import { ReleaseUseUnknownError } from "../cli/lib/release-uses.mjs";
import { lifecycleHookCommand } from "../cli/lib/orchestration-integration-entries.mjs";
import { mutateOrchestrationIntegrations } from "../cli/lib/orchestration-integration.mjs";
import { relayEntry, writeInstalledRelease } from "./lib/installed-release-fixture.mjs";

const CLI = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

const NOTHING = { processes: {}, sessions: {} };
const nobody = { machineUse: () => NOTHING };

/** An account with releases 0.2.1, 0.2.2 and 0.2.3, the last one installed. */
function account({ dureHome: homeName = ".dure" } = {}) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), "dure-releases-")));
  roots.push(home);
  const installRoot = join(home, ".local", "share", "hebbian-ide-cli");
  const [old, older, current] = ["0.2.2", "0.2.1", "0.2.3"].map((version) =>
    writeInstalledRelease(installRoot, version),
  );
  symlinkSync(`versions/${current}`, join(installRoot, "current"));
  const dureHome = join(home, homeName);
  mkdirSync(join(dureHome, "backend"), { recursive: true, mode: 0o700 });
  const store = installedReleaseStore({
    cliScriptPath: join(installRoot, "current", "bin", "dure.mjs"),
    environment: { HOME: home, DURE_HOME: dureHome },
    platform: "linux",
  });
  const write = (path, contents) => {
    mkdirSync(dirname(join(home, path)), { recursive: true });
    writeFileSync(join(home, path), contents, { mode: 0o600 });
  };
  return {
    home,
    installRoot,
    store,
    old,
    older,
    current,
    write,
    versions: () => readdirSync(join(installRoot, "versions")).sort(),
    path: (id, file = "bin/node") => join(installRoot, "versions", id, file),
  };
}

const usesOf = (report, id) => report.kept.find((release) => release.id === id)?.uses.map(({ use }) => use);
const ids = (releases) => releases.map(({ id }) => id).sort();

/** The record `dure integration install` leaves of one project folder. */
function recordFolder({ home, write }, folder, { release, device = lstatSync(home, { bigint: true }).dev.toString() }) {
  const entry = { folder, device, provider: "claude", release, files: [join(folder, ".mcp.json")] };
  write(
    ".dure/integration-folders.json",
    JSON.stringify({ schemaVersion: 1, kind: "dure.integration_folders", folders: [entry] }),
  );
}

/** Each place that names a release, as it is written on a real host. */
const NAMED_BY = {
  "a command the person runs": [
    "command",
    ({ home, path, old }) => {
      mkdirSync(join(home, ".local", "bin"));
      symlinkSync(path(old, "bin/dure.mjs"), join(home, ".local", "bin", "hebbian-ide"));
    },
  ],
  "a link a person made into it": [
    "command",
    ({ home, path, old }) => {
      mkdirSync(join(home, ".local", "bin"));
      symlinkSync(path(old, "bin/hmux"), join(home, ".local", "bin", "my-hmux"));
    },
  ],
  "the install's own command": [
    "command",
    ({ installRoot, path, old }) => {
      mkdirSync(join(installRoot, "bin"));
      symlinkSync(path(old, "bin/dure.mjs"), join(installRoot, "bin", "dure"));
    },
  ],
  "the backend's record": [
    "backend_record",
    ({ write, path, old }) =>
      write(
        ".dure/backend/control-plane.json",
        JSON.stringify({ controlPlaneIdentity: { executablePath: path(old, "bin/dure-control-plane") } }),
      ),
  ],
  "a replacement of the backend under way": [
    "backend_record",
    ({ write, path, old }) =>
      write(".dure/backend/replacement-intents/local-v1-a.json", JSON.stringify({ target: path(old) })),
  ],
  "a backend that another one still waits to replace": [
    "backend_record",
    ({ write, path, old }) =>
      write(
        ".dure/backend/control-plane.generation-1.replaced.json",
        JSON.stringify({ controlPlaneIdentity: { executablePath: path(old, "bin/dure-control-plane") } }),
      ),
  ],
  "an install that can still be undone": [
    "install_backup",
    ({ home, write, old }) => {
      write(".cache/dure-backend-install-rollback/run", "0");
      symlinkSync(`versions/${old}`, join(home, ".cache/dure-backend-install-rollback/5"));
    },
  ],
  "a hook the backend published": [
    "published_file",
    ({ write, path, old }) =>
      write(".dure/managed-backend-hooks/managed-pi-extension.mjs", `const runtime = "${path(old)}";`),
  ],
  "a hook at the top of the Dure home": [
    "published_file",
    ({ write, path, old }) => write(".dure/managed-claude-backend-hook.sh", `exec '${path(old)}'\n`),
  ],
  "Claude's settings": [
    "provider_settings",
    ({ write, path, old }) =>
      write(".claude.json", JSON.stringify({ mcpServers: { "dure-orchestration": relayEntry("claude", path(old, "bin")) } })),
  ],
  "Codex's settings": [
    "provider_settings",
    ({ write, path, old }) => {
      const { command, args } = relayEntry("codex", path(old, "bin"));
      write(".codex/config.toml", `[mcp_servers.dure-orchestration]\ncommand = ${JSON.stringify(command)}\nargs = ${JSON.stringify(args)}\n`);
    },
  ],
  "a Codex account's copy of the settings": [
    "provider_settings",
    ({ write, path, old }) => {
      const { command, args } = relayEntry("codex", path(old, "bin"));
      write(".dure/accounts/codex-2/config.toml", `[mcp_servers.dure-orchestration]\ncommand = ${JSON.stringify(command)}\nargs = ${JSON.stringify(args)}\n`);
    },
  ],
  "a Claude account's copy of the settings": [
    "provider_settings",
    ({ write, path, old }) =>
      write(".dure/accounts/claude-2/.claude.json", JSON.stringify({ mcpServers: { "dure-orchestration": relayEntry("claude", path(old, "bin")) } })),
  ],
  "a Claude account's hooks": [
    "provider_settings",
    ({ home, write, path, old }) => {
      const command = lifecycleHookCommand(path(old), join(home, ".claude/dure/orchestration/orchestration-lifecycle.mjs"));
      write(".dure/accounts/claude-2/settings.json", JSON.stringify({ hooks: { SessionStart: [{ hooks: [{ type: "command", command }] }] } }));
    },
  ],
  "a person's own server in Claude's settings": [
    "own_settings",
    ({ write, path, old }) => write(".claude.json", JSON.stringify({ mcpServers: { mine: { command: path(old), args: ["mine.mjs"] } } })),
  ],
  "a person's own hook": [
    "own_settings",
    ({ write, path, old }) =>
      write(".claude/settings.json", JSON.stringify({ hooks: { Stop: [{ hooks: [{ type: "command", command: `${path(old)} x.mjs` }] }] } })),
  ],
  "a person's own server in a Codex account": [
    "own_settings",
    ({ write, path, old }) => write(".dure/accounts/codex-2/config.toml", `[mcp_servers.mine]\ncommand = "${path(old)}"\n`),
  ],
  "settings that can't be read as settings": [
    "own_settings",
    ({ write, path, old }) => write(".codex/hooks.json", `{ "${path(old)}"`),
  ],
  "a project folder an integration was installed into": [
    "project_settings",
    ({ home, write, path, old }) => {
      write("anywhere/.mcp.json", JSON.stringify({ command: path(old) }));
      recordFolder({ home, write }, join(home, "anywhere"), { release: "0.1.0+since-updated" });
    },
  ],
  "a recorded project folder on a drive that is not mounted": [
    "project_settings",
    ({ home, write, old }) =>
      recordFolder({ home, write }, join(home, "drive", "app"), { release: old, device: "1" }),
  ],
  "a project the backend knows": [
    "project_settings",
    ({ home, write, path, old }) => {
      write("work/app/.mcp.json", JSON.stringify({ command: path(old) }));
      write(".dure/backend-projects.json", JSON.stringify({ projects: [{ root: join(home, "work/app") }] }));
    },
  ],
};

describe("the uses that keep an installed release", () => {
  it.each(Object.entries(NAMED_BY))("%s keeps it, and the unused one goes", (_name, [use, name]) => {
    const fixture = account();
    name(fixture);

    const report = removeUnusedReleases(fixture.store, nobody);

    expect(report.unknown).toBeNull();
    expect(usesOf(report, fixture.old)).toEqual([use]);
    expect(report.removed.map(({ version }) => version)).toEqual(["0.2.1"]);
    expect(fixture.versions()).toEqual([fixture.old, fixture.current].sort());
  });

  it("reads the Dure home in use, and the account's own", () => {
    for (const home of ["custom-dure", ".dure"]) {
      const fixture = account({ dureHome: "custom-dure" });
      fixture.write(`${home}/managed-claude-backend-hook.sh`, `exec '${fixture.path(fixture.old)}'\n`);

      expect(usesOf(removeUnusedReleases(fixture.store, nobody), fixture.old)).toEqual(["published_file"]);
    }
  });

  it("a recorded project folder that is gone names nothing", () => {
    const fixture = account();
    recordFolder(fixture, join(fixture.home, "deleted"), { release: fixture.old });

    expect(ids(removeUnusedReleases(fixture.store, nobody).removed)).toEqual([fixture.old, fixture.older].sort());
  });

  it("a running process and a session keep the release they came from", () => {
    const fixture = account();
    const asked = [];
    const machineUse = (controlPlane, releases, discoveryRoots) => {
      asked.push({ controlPlane, releases: [...releases].sort(), discoveryRoots });
      return {
        processes: { [fixture.old]: [41, 42] },
        // A session names the Hmux build its release carries, by version and
        // commit. One whose release is gone already keeps nothing.
        sessions: { "0.2.1+b265a9e0733b": ["durable_ready_receipt"], "0.1.9+c0ffee": ["live_host"] },
      };
    };
    fixture.write(
      ".dure/backend/control-plane.json",
      JSON.stringify({ hmuxDiscoveryRoot: "/elsewhere/hmux-hosts" }),
    );

    const report = removeUnusedReleases(fixture.store, { machineUse });

    expect(report.removed).toEqual([]);
    expect(report.kept.find(({ id }) => id === fixture.old).uses).toEqual([{ use: "process", by: [41, 42] }]);
    expect(report.kept.find(({ id }) => id === fixture.older).uses).toEqual([
      { use: "session", by: ["0.2.1+b265a9e0733b"] },
    ]);
    expect(asked[0]).toEqual({
      controlPlane: fixture.path(fixture.current, "bin/dure-control-plane"),
      releases: [fixture.old, fixture.older, fixture.current].sort(),
      discoveryRoots: ["/elsewhere/hmux-hosts"],
    });
  });

  it("a session keeps the release whose Hmux it runs, whatever version that Hmux has", () => {
    const fixture = account();
    const other = writeInstalledRelease(fixture.installRoot, "0.2.0", { hmuxBuild: "0.1.9+96e018e3a7d8" });
    const machineUse = () => ({ processes: {}, sessions: { "0.1.9+96e018e3a7d8": ["durable_ready_receipt"] } });

    const report = removeUnusedReleases(fixture.store, { machineUse });

    expect(usesOf(report, other)).toEqual(["session"]);
    expect(ids(report.removed)).toEqual([fixture.old, fixture.older].sort());
  });

  it("keeps a release that comes into use while the unused ones are checked", () => {
    const fixture = account();
    let reads = 0;
    const machineUse = () => {
      reads += 1;
      return reads === 1 ? NOTHING : { processes: { [fixture.old]: [7] }, sessions: {} };
    };

    const report = removeUnusedReleases(fixture.store, { machineUse });

    expect(usesOf(report, fixture.old)).toEqual(["process"]);
    expect(report.removed.map(({ version }) => version)).toEqual(["0.2.1"]);
    expect(existsSync(fixture.path(fixture.old))).toBe(true);
  });
});

/** Answers the reads of one cleanup in turn, the last answer from then on. */
function inTurn(...answers) {
  let reads = 0;
  return () => {
    const answer = answers[Math.min(reads, answers.length - 1)];
    reads += 1;
    if (answer instanceof Error) throw answer;
    return answer;
  };
}

describe("after a release left its place", () => {
  const started = (id) => ({ processes: { [id]: [7] }, sessions: {} });

  it("puts back one a process started from between the last read and the move", () => {
    const fixture = account();

    const report = removeUnusedReleases(fixture.store, {
      machineUse: inTurn(NOTHING, NOTHING, started(fixture.old)),
    });

    expect(usesOf(report, fixture.old)).toEqual(["process"]);
    expect(ids(report.removed)).toEqual([fixture.older]);
    expect(fixture.versions()).toEqual([fixture.old, fixture.current].sort());
    expect(readdirSync(fixture.installRoot).sort()).toEqual(["current", "versions"]);
  });

  it("puts back one a session started from, found by the Hmux it carries", () => {
    const fixture = account();
    const other = writeInstalledRelease(fixture.installRoot, "0.2.0", { hmuxBuild: "0.1.9+96e018e3a7d8" });
    const session = { processes: {}, sessions: { "0.1.9+96e018e3a7d8": ["live_host"] } };

    const report = removeUnusedReleases(fixture.store, { machineUse: inTurn(NOTHING, NOTHING, session) });

    expect(usesOf(report, other)).toEqual(["session"]);
    expect(fixture.versions()).toEqual([other, fixture.current].sort());
  });

  it("puts every one back when that cannot be read", () => {
    const fixture = account();

    const report = removeUnusedReleases(fixture.store, {
      machineUse: inTurn(NOTHING, NOTHING, new ReleaseUseUnknownError("the processes could not be read")),
    });

    expect(report).toMatchObject({ removed: [], unknown: "the processes could not be read", misplaced: [] });
    expect(fixture.versions()).toHaveLength(3);
    expect(readdirSync(fixture.installRoot).sort()).toEqual(["current", "versions"]);
  });

  it("never deletes one it could not put back, in that run or a later one, while something uses it", () => {
    const fixture = account();
    const inUse = started(fixture.old);
    // Its place is taken by the time it would go back.
    let reads = 0;
    const machineUse = () => {
      reads += 1;
      if (reads < 3) return NOTHING;
      if (reads === 3) mkdirSync(fixture.path(fixture.old, "bin"), { recursive: true });
      return inUse;
    };

    const first = removeUnusedReleases(fixture.store, { machineUse });

    const holding = expect.stringContaining(`.remove.${fixture.old}.`);
    expect(first.misplaced).toEqual([{ id: fixture.old, path: holding, reason: expect.stringMatching(/ENOTEMPTY|EEXIST/) }]);
    expect(ids(first.removed)).toEqual([fixture.older]);

    const second = removeUnusedReleases(fixture.store, { machineUse });
    expect(second.misplaced).toEqual([{ id: fixture.old, path: holding, reason: null }]);
    expect(existsSync(join(second.misplaced[0].path, "bin", "node"))).toBe(true);
    const unread = removeUnusedReleases(fixture.store, {
      machineUse: () => {
        throw new ReleaseUseUnknownError("no answer");
      },
    });
    expect(unread).toMatchObject({ unknown: "no answer", unfinished: [{ id: fixture.old, path: holding }] });
    expect(existsSync(second.misplaced[0].path)).toBe(true);

    // Once nothing uses it, the next cleanup finishes it.
    expect(removeUnusedReleases(fixture.store, nobody).misplaced).toEqual([]);
    expect(existsSync(second.misplaced[0].path)).toBe(false);
  });
});

/** Each read that can fail, and what the report must name. */
const UNKNOWN = {
  "a settings file that cannot be read": [
    ({ home }) => mkdirSync(join(home, ".claude.json")),
    /\.claude\.json could not be read/,
  ],
  "a settings folder behind a link that leads nowhere": [
    ({ home }) => symlinkSync(join(home, "not-mounted"), join(home, ".codex")),
    /\.codex could not be read/,
  ],
  "a list of projects that is damaged": [
    ({ write }) => write(".dure/backend-projects.json", "{"),
    /backend-projects\.json could not be read/,
  ],
  "a list of projects that names no folder for one": [
    ({ write }) => write(".dure/backend-projects.json", JSON.stringify({ projects: [{ id: "app" }] })),
    /backend-projects\.json could not be read \(invalid\)/,
  ],
  "a list of integration folders that is damaged": [
    ({ write }) => write(".dure/integration-folders.json", JSON.stringify({ schemaVersion: 2 })),
    /integration-folders\.json could not be read/,
  ],
  "a backend record that is damaged": [
    ({ write }) => write(".dure/backend/control-plane.json", "{"),
    /control-plane\.json could not be read/,
  ],
};

describe("when Dure cannot tell what is in use", () => {
  it.each(Object.entries(UNKNOWN))("%s stops every removal and is named", (_name, [damage, named]) => {
    const fixture = account();
    damage(fixture);

    const report = removeUnusedReleases(fixture.store, nobody);

    expect(report.unknown).toMatch(named);
    expect(report.removed).toEqual([]);
    expect(fixture.versions()).toHaveLength(3);
  });

  it("so do a missing link to the installed release and releases of another account", () => {
    const unlinked = account();
    rmSync(join(unlinked.installRoot, "current"));
    expect(removeUnusedReleases(unlinked.store, nobody).unknown).toMatch(/current is missing/);
    expect(unlinked.versions()).toHaveLength(3);

    const foreign = account();
    const uid = process.getuid();
    vi.spyOn(process, "getuid").mockReturnValue(uid + 1);
    const report = removeUnusedReleases(foreign.store, nobody);
    vi.restoreAllMocks();
    expect(report.unknown).toMatch(/versions could not be read/);
    expect(foreign.versions()).toHaveLength(3);
  });

  it("so do processes and sessions that cannot be read, before or right at the removal", () => {
    for (const failing of [1, 2]) {
      const fixture = account();
      let reads = 0;
      const machineUse = () => {
        reads += 1;
        if (reads === failing) throw new ReleaseUseUnknownError("1 session record(s) cannot be read");
        return NOTHING;
      };

      const report = removeUnusedReleases(fixture.store, { machineUse });

      expect(report.unknown).toBe("1 session record(s) cannot be read");
      expect(fixture.versions()).toHaveLength(3);
    }
  });

  it("reads processes and sessions through the release's own control plane", () => {
    const fixture = account();
    const controlPlane = (script) =>
      writeFileSync(fixture.store.controlPlane, `#!/bin/sh\n${script}\n`, { mode: 0o755 });

    controlPlane(`input=$(cat); case "$1 $input" in "release-use {\\"schemaVersion\\":1,"*) ;; *) exit 3;; esac
      echo '{"schemaVersion":1,"processes":{"${fixture.old}":[9]},"sessions":{}}'`);
    expect(usesOf(removeUnusedReleases(fixture.store), fixture.old)).toEqual(["process"]);

    // It names itself where it runs from the release that is asked for.
    controlPlane(`cat > /dev/null; echo "{\\"schemaVersion\\":1,\\"processes\\":{\\"${fixture.old}\\":[$$]},\\"sessions\\":{}}"`);
    expect(releasesRun(fixture.store)).toBe(false);

    controlPlane("echo 'dure-control-plane: which processes name a path can only be read on Linux' >&2; exit 1");
    expect(removeUnusedReleases(fixture.store).unknown).toBe(
      "which processes name a path can only be read on Linux",
    );

    controlPlane("echo not-json");
    expect(removeUnusedReleases(fixture.store).unknown).toBe(
      "the running processes and sessions could not be read",
    );
  });
});

describe("removing an installed release", () => {
  it("removes the unused ones whole and says what they took", () => {
    const fixture = account();

    const report = removeUnusedReleases(fixture.store, nobody);

    expect(ids(report.removed)).toEqual([fixture.old, fixture.older].sort());
    expect(report.removed.every(({ bytes }) => bytes > 0)).toBe(true);
    expect(fixture.versions()).toEqual([fixture.current]);
    expect(readdirSync(fixture.installRoot).sort()).toEqual(["current", "versions"]);
    expect(removeUnusedReleases(fixture.store, nobody)).toMatchObject({ removed: [], unfinished: [], unknown: null });
  });

  it("takes every unused release out of use at once, before it deletes the first", () => {
    const fixture = account();
    const left = [];
    const deleteTree = (path) => {
      left.push(fixture.versions());
      rmSync(path, { recursive: true });
      return null;
    };

    expect(removeUnusedReleases(fixture.store, { ...nobody, deleteTree }).removed).toHaveLength(2);
    expect(left).toEqual([[fixture.current], [fixture.current]]);
  });

  it("leaves a folder that is no release, a link and a changed release, and names them", () => {
    const fixture = account();
    const versions = join(fixture.installRoot, "versions");
    const elsewhere = join(fixture.home, "elsewhere");
    const linked = writeInstalledRelease(elsewhere, "0.2.0");
    symlinkSync(join(elsewhere, "versions", linked), join(versions, linked));
    mkdirSync(join(versions, "notes"));
    writeFileSync(fixture.path(fixture.old, "bin/added-by-a-package-manager"), "");

    const report = removeUnusedReleases(fixture.store, nobody);

    expect(report.unrecognized).toEqual([linked, "notes"]);
    expect(report.changed).toEqual([fixture.old]);
    expect(ids(report.removed)).toEqual([fixture.older]);
    expect(existsSync(join(elsewhere, "versions", linked, "install.json"))).toBe(true);
    expect(fixture.versions()).toHaveLength(4);
  });

  it("does not follow a link inside a release", () => {
    const fixture = account();
    const outside = join(fixture.home, "outside");
    mkdirSync(outside);
    writeFileSync(join(outside, "mine"), "kept");
    const holding = join(fixture.installRoot, `.remove.${fixture.old}.0a1b2c3d`);
    renameSync(join(fixture.installRoot, "versions", fixture.old), holding);
    symlinkSync(outside, join(holding, "bin", "linked"));

    expect(removeUnusedReleases(fixture.store, nobody).unfinished).toEqual([]);
    expect(existsSync(holding)).toBe(false);
    expect(existsSync(join(outside, "mine"))).toBe(true);
  });

  it("finishes a removal that was cut halfway, and never counts it as removed", () => {
    const fixture = account();
    const holding = join(fixture.installRoot, `.remove.${fixture.old}.0a1b2c3d`);
    renameSync(join(fixture.installRoot, "versions", fixture.old), holding);
    rmSync(join(holding, "install.json"));
    // Not one of Dure's: a person's own folder of nearly that name stays.
    mkdirSync(join(fixture.installRoot, ".remove.mine"));

    const report = removeUnusedReleases(fixture.store, nobody);

    expect(existsSync(holding)).toBe(false);
    expect(existsSync(join(fixture.installRoot, ".remove.mine"))).toBe(true);
    expect(ids(report.removed)).toEqual([fixture.older]);
    expect(report.unfinished).toEqual([]);
  });

  it("deletes read-only files and folders inside a release", () => {
    const fixture = account();
    chmodSync(fixture.path(fixture.old), 0o555);
    chmodSync(fixture.path(fixture.old, "bin/lib"), 0o555);
    chmodSync(fixture.path(fixture.old, "bin"), 0o555);
    chmodSync(join(fixture.installRoot, "versions", fixture.old), 0o555);

    const report = removeUnusedReleases(fixture.store, nobody);

    expect(ids(report.removed)).toEqual([fixture.old, fixture.older].sort());
    expect(report.unfinished).toEqual([]);
  });

  it("names a release it could not delete, without counting it as removed", () => {
    const fixture = account();
    const deleteTree = (path) => (basename(path).includes(fixture.old) ? "ENOSPC" : null);

    const report = removeUnusedReleases(fixture.store, { ...nobody, deleteTree });

    expect(ids(report.removed)).toEqual([fixture.older]);
    expect(report.unfinished).toEqual([
      { id: fixture.old, path: expect.stringContaining(`.remove.${fixture.old}.`), reason: "ENOSPC" },
    ]);
    expect(lstatSync(report.unfinished[0].path).isDirectory()).toBe(true);
  });

  it("changes nothing when the installer's lock cannot be taken", () => {
    const fixture = account();
    chmodSync(fixture.installRoot, 0o555);
    try {
      expect(() => removeUnusedReleases(fixture.store, nobody)).toThrow(/^nothing was removed, because .* could not be locked \(EACCES/);
    } finally {
      chmodSync(fixture.installRoot, 0o755);
    }
    expect(fixture.versions()).toHaveLength(3);
  });

  it("is done on Linux, by the installed release only", () => {
    const fixture = account();
    const store = (cliScriptPath, platform = "linux") =>
      installedReleaseStore({ cliScriptPath, environment: { HOME: fixture.home }, platform });
    const channels = join(fixture.installRoot, "channels", "dev-qa");
    const development = writeInstalledRelease(channels, "0.2.9", { channel: "dev-qa" });

    expect(() => store(fixture.path(fixture.old, "bin/dure.mjs"))).toThrow(
      `this dure is ${fixture.old}, but ${fixture.current} is installed`,
    );
    for (const script of [
      new URL("../cli/dure.mjs", import.meta.url).pathname,
      join(channels, "versions", development, "bin", "dure.mjs"),
    ]) {
      expect(() => store(script)).toThrow("this dure is not an installed release");
    }
    expect(() => store(fixture.path(fixture.current, "bin/dure.mjs"), "darwin")).toThrow("only on Linux");
  });
});

describe("the releases in the plan for removing the backend", () => {
  /** An account with one more release for each place that can name one, one
   * with a changed file, one that only a process uses, one that a terminal runs
   * on, one that a cleanup left and a folder of the person's. */
  function everyCase() {
    const there = account();
    const { installRoot, path } = there;
    const named = Object.entries(NAMED_BY).map(([what, [, write]], index) => {
      const id = writeInstalledRelease(installRoot, `0.1.${index}`);
      return { what, id, write: () => write({ ...there, old: id }) };
    });
    const changed = writeInstalledRelease(installRoot, "0.3.1");
    writeFileSync(path(changed), "mine");
    const ended = writeInstalledRelease(installRoot, "0.3.2");
    const terminal = writeInstalledRelease(installRoot, "0.3.3");
    const cut = `0.3.4+${"a".repeat(16)}`;
    mkdirSync(join(installRoot, `.remove.${cut}.${"b".repeat(8)}`));
    const cutInUse = `0.3.5+${"a".repeat(16)}`;
    mkdirSync(join(installRoot, `.remove.${cutInUse}.${"b".repeat(8)}`));
    mkdirSync(join(installRoot, "versions", "notes"));
    return { ...there, named, changed, ended, terminal, cut, cutInUse };
  }
  const planned = (store, machineUse) =>
    parseInstalledReleases(Buffer.from(`releases=${JSON.stringify({ kind: "dure.releases", ...listInstalledReleases(store, { machineUse }) })}`));
  const named = (releases) => releases.map(({ name }) => name).sort();

  it.each(Object.keys(NAMED_BY))("are the ones a removal takes, with one named by %s", (what) => {
    const there = everyCase();
    const { home, installRoot, store, current, changed, ended, terminal, cut, cutInUse } = there;
    there.named.find((release) => release.what === what).write();
    const sessions = { "0.3.3+c0ffee000000": ["s-1"], "0.3.5+c0ffee000000": ["s-2"] };
    const plan = planned(store, () => ({ processes: { [current]: [41], [ended]: [42] }, sessions }));
    expect(named(plan.releases)).toContain(ended);
    expect(named(plan.keptReleases)).toEqual(expect.arrayContaining([changed, terminal, cutInUse]));

    // The removal's own two steps: the integration's uninstall, which leaves a
    // file alone that doesn't name it, and the releases once nothing runs.
    mutateOrchestrationIntegrations({
      action: "uninstall", cliScriptPath: CLI, channel: "test", homeDirectory: home, global: true, approval: true,
    });
    const report = removeReleasesWithBackend(store, { lock: holdInstalledReleases(store).lock, machineUse: () => ({ processes: { [current]: [process.pid] }, sessions }) });

    expect(ids(report.removed)).toEqual(named([...plan.releases, ...plan.leftovers]));
    const stayed = [...ids(report.kept), ...ids(report.misplaced)];
    expect(stayed.sort()).toEqual(named(plan.keptReleases));
    expect(report.changed).toEqual([changed]);
    expect(report.unrecognized).toEqual(plan.unknownReleases);
    expect(named(plan.leftovers)).toEqual([cut]);
    expect(readdirSync(installRoot).filter((name) => name.startsWith(".remove.")).map((name) => name.slice(8, -9))).toEqual([cutInUse]);
  });

  it("are asked from the release in use there, and an older one says that it can't tell", () => {
    const { home, installRoot, current } = account();
    const ask = () => spawnSync("/bin/sh", ["-s"], { input: HOST_RELEASES_SCRIPT, env: { HOME: home, PATH: process.env.PATH } }).stdout;
    expect(parseInstalledReleases(ask())).toBeNull();
    const bin = join(installRoot, "versions", current, "bin");
    // One that lists its releases and can't remove itself yet.
    writeFileSync(join(bin, "lib", "installed-releases.mjs"), "");
    expect(parseInstalledReleases(ask())).toBeNull();
    writeFileSync(join(bin, "lib", "backend-remove-here.mjs"), "");
    const list = JSON.stringify({ kind: "dure.releases", releases: [], leftovers: [], unrecognized: ["notes"] });
    writeFileSync(join(bin, "dure.mjs"), `#!/bin/sh\n[ "$*" = "backend releases --json" ] || exit 1\nprintf '${list}'\ncat\nexit 2\n`);
    expect(parseInstalledReleases(ask())).toMatchObject({ releases: [], unknownReleases: ["notes"] });
  });

  const use = { use: "current", by: ["/x"] };
  const release = { id: "0.2.1+a", bytes: 1, changed: false, uses: [use] };
  const list = { kind: "dure.releases", releases: [release], leftovers: [], unrecognized: [] };
  it.each([
    ["a list after a greeting", list, "Welcome!\n{ hi }\n", (read) => expect(read.releases).toHaveLength(1)],
    ["a list from before it said which changed", { ...list, releases: [{ ...release, changed: undefined }] }, "", (read) => expect(read).toBeNull()],
    ["a list from before it named leftovers", { ...list, leftovers: undefined }, "", (read) => expect(read).toBeNull()],
    ["no releases", { ...list, releases: undefined }, "", (read) => expect(read).toEqual({ unread: "the installed releases" })],
    ["a release without uses", { ...list, releases: [{ ...release, uses: undefined }] }, "", (read) => expect(read).toEqual({ unread: "the installed releases" })],
    ["a use that names nothing", { ...list, releases: [{ ...release, uses: [{ use: "current" }] }] }, "", (read) => expect(read).toEqual({ unread: "the installed releases" })],
    ["a name that is no text", { ...list, releases: [{ ...release, uses: [{ use: "current", by: [{ toString: 1 }] }] }] }, "", (read) => expect(read).toEqual({ unread: "the installed releases" })],
  ])("are read from %s", (_what, said, before, check) => {
    check(parseInstalledReleases(Buffer.from(`${before}releases=${JSON.stringify(said)}\n`)));
  });
});

describe("removing every release with the backend", () => {
  it("takes the release that does the work last, and reads its uses from where it lies then", () => {
    const { home, installRoot } = account();
    const own = writeInstalledRelease(installRoot, "0.2.9", {
      controlPlane: `cat > /dev/null\necho '{"processes":{},"sessions":{}}'\n`,
    });
    const inUse = join(installRoot, "current");
    rmSync(inUse);
    symlinkSync(`versions/${own}`, inUse);
    const store = installedReleaseStore({
      cliScriptPath: join(inUse, "bin", "dure.mjs"), environment: { HOME: home }, platform: "linux",
    });
    // While any other goes, the one in use still works: a removal that is cut
    // off there can be started again.
    const works = [];
    const report = removeReleasesWithBackend(store, { lock: holdInstalledReleases(store).lock,
      deleteTree: (folder) => {
        works.push(existsSync(join(inUse, "bin", "dure.mjs")));
        rmSync(folder, { recursive: true });
        return null;
      },
    });
    expect(report.unknown).toBeNull();
    expect(report.removed.at(-1).id).toBe(own);
    expect(works).toEqual([true, true, true, false]);
    expect(existsSync(installRoot)).toBe(false);
  });
});

describe("what a cleanup says", () => {
  const quiet = {
    integrations: [],
    removed: [],
    kept: [{ id: "0.2.3+a", version: "0.2.3", uses: [{ use: "current", by: ["/x"] }] }],
    changed: [],
    unrecognized: [],
    misplaced: [],
    unfinished: [],
    unknown: null,
  };

  it("says nothing when there was nothing to remove", () => {
    expect(releaseCleanupLines(quiet)).toEqual([]);
  });

  it("names the removed, the kept with why, and what needs a person", () => {
    expect(
      releaseCleanupLines(
        {
          ...quiet,
          integrations: [
            { provider: "codex", state: "refreshed" },
            { provider: "claude", state: "needs_approval", command: "dure integration update --global" },
          ],
          removed: [
            { id: "0.2.0+b", version: "0.2.0", bytes: 100 * 1024 * 1024 },
            { id: "0.2.1+c", version: "0.2.1", bytes: 150 * 1024 * 1024 },
          ],
          kept: [
            ...quiet.kept,
            {
              id: "0.2.2+d",
              version: "0.2.2",
              uses: [
                { use: "provider_settings", by: ["/home/x/.claude.json"] },
                { use: "process", by: ["7", "8"] },
              ],
            },
          ],
          unfinished: [{ id: "0.1.9+e", path: "/r/.remove.0.1.9+e.00000000", reason: "EACCES" }],
        },
        { there: true },
      ),
    ).toEqual([
      "Claude's Dure integration there stays on its older release: it was changed, or this release asks for more. To approve this one: dure integration update --global",
      "Removed 2 older Dure releases there, 250 MiB: 0.2.0, 0.2.1",
      "Dure 0.2.2 stays there, used by Claude's or Codex's settings, 2 running processes",
      "0.1.9+e is not deleted yet there (EACCES): /r/.remove.0.1.9+e.00000000. The next cleanup tries again.",
    ]);
  });

  it("names a release in use that is out of its place, and what is left, whatever else it could not read", () => {
    const cleanup = {
      ...quiet,
      misplaced: [{ id: "0.2.2+d", path: "/r/.remove.0.2.2+d.00000000", reason: "ENOTEMPTY" }],
      unfinished: [{ id: "0.2.1+c", path: "/r/.remove.0.2.1+c.00000000", reason: "EACCES" }],
      unknown: "/x could not be read",
    };

    expect(releaseCleanupLines(cleanup, { there: true })).toEqual([
      "No older Dure release was removed there: /x could not be read",
      "0.2.2+d is out of its place there and could not go back (ENOTEMPTY): /r/.remove.0.2.2+d.00000000. It is not deleted while anything uses it.",
      "0.2.1+c is not deleted yet there (EACCES): /r/.remove.0.2.1+c.00000000. The next cleanup tries again.",
    ]);
  });

  it("says why nothing was removed", () => {
    expect(releaseCleanupLines({ ...quiet, unknown: "/x could not be read" }, { there: true })).toEqual([
      "No older Dure release was removed there: /x could not be read",
    ]);
  });
});
