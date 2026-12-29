import {
  chmodSync, existsSync, lstatSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, symlinkSync, unlinkSync, writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { holdFileLock } from "../cli/lib/account-overlay-lock.mjs";
import { removalVoice } from "../cli/lib/backend-remove-here.mjs";
import { stopsDigest } from "../cli/lib/backend-stops.mjs";
import { acquireDureCliMutationLock } from "../cli/lib/dure-cli-mutation-lock.mjs";
import { removalServer, tree } from "./lib/backend-removal-rig.mjs";
import { GENERATION } from "./lib/backend-remove-server.mjs";
import { hmuxSession } from "./lib/dure-session-test-fixture.mjs";

const roots = [];
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllEnvs();
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});
const server = (options) => removalServer(roots, options);
const sessions = (...list) => ({ schemaVersion: 1, complete: true, sessions: list });
const agent = sessions(hmuxSession(1, { provider_id: "claude", health: "healthy" }));
const nightly = {
  schemaVersion: 1, scheduleId: "nightly", revision: 1, name: "Nightly", enabled: true, expression: "0 3 * * *", timezone: "Asia/Seoul",
  runTemplate: { projectId: "shop", providerId: "codex", prompt: "test", permissionMode: "default" }, createdAtMs: 1, updatedAtMs: 1,
};
const codeOf = (attempt) => attempt.then(() => null, ({ code }) => code ?? "no code");
const record = (there) => there.at(".dure/backend/removal.json");

describe.skipIf(process.platform === "win32")("the removal that runs on the server", () => {
  it("pauses the schedules in the checked plan before shutdown and keeps them off across setup", async () => {
    let saved = { ...nightly };
    const there = server({ answers: {
      "schedule.list": () => ({ schemaVersion: 1, complete: true, schedules: [saved] }),
      "schedule.show": () => ({ schemaVersion: 1, schedule: saved }),
      "schedule.put": ({ expectedRevision, enabled, pausedByRemoval }) => {
        expect(pausedByRemoval).toBe(true);
        expect(expectedRevision).toBe(saved.revision);
        saved = { ...saved, enabled, revision: saved.revision + 1 };
        return { schemaVersion: 1, schedule: saved };
      },
    } });
    const stops = stopsDigest({ schedules: ["nightly"], phones: [], teams: [] });
    await there.remove({ stops });
    expect(there.asked.indexOf("schedule.put")).toBeGreaterThan(there.asked.indexOf("phone_hub.disable"));
    expect(there.asked.indexOf("schedule.put")).toBeLessThan(there.asked.indexOf("backend.shutdown"));
    there.start();
    const { result } = await there.request(null, { operation: "schedule.list" });
    expect(result.schedules).toEqual([{ ...nightly, revision: 2, enabled: false }]);
  });

  it("leaves the backend running if a schedule cannot be paused and resumes from a fresh plan", async () => {
    const there = server({ answers: {
      "schedule.list": { schemaVersion: 1, complete: true, schedules: [nightly] },
      "schedule.show": { schemaVersion: 1, schedule: nightly },
      "schedule.put": { schemaVersion: 1, schedule: nightly },
    } });
    const stops = stopsDigest({ schedules: ["nightly"], phones: [], teams: [] });
    await expect(there.remove({ stops })).rejects.toThrow(/nightly/);
    expect(there.asked).not.toContain("backend.shutdown");
    there.answers["schedule.list"].schedules = [{ ...nightly, enabled: false }];
    await there.remove();
    expect(there.asked.filter((op) => op === "schedule.put")).toHaveLength(1);
    expect(there.state.runs).toBe(false);
  });

  it("resumes after pausing just one schedule and being cut off before shutdown", async () => {
    const saved = [{ ...nightly }, { ...nightly, scheduleId: "weekly" }];
    const there = server({ answers: {
      "schedule.list": () => ({ schemaVersion: 1, complete: true, schedules: saved }),
      "schedule.show": ({ scheduleId }) => ({ schemaVersion: 1, schedule: saved.find((s) => s.scheduleId === scheduleId) }),
      "schedule.put": ({ scheduleId }) => {
        if (scheduleId === "weekly" && there.steps.filter((s) => s === "backend").length === 1) return {};
        const entry = saved.find((s) => s.scheduleId === scheduleId);
        entry.enabled = false;
        entry.revision++;
        return { schemaVersion: 1, schedule: entry };
      },
    } });
    const attempt = (schedules) => there.remove({ stops: stopsDigest({ schedules, phones: [], teams: [] }) });
    await expect(attempt(["nightly", "weekly"])).rejects.toThrow(/weekly/);
    expect(there.asked).not.toContain("backend.shutdown");
    expect(saved.map((s) => s.enabled)).toEqual([false, true]);
    await attempt(["weekly"]);
    expect(saved.map((s) => s.revision)).toEqual([2, 2]);
    expect(there.state.runs).toBe(false);
  });

  it.each([".dure", ".local/share/hebbian-ide-cli"])("preserves Gemini for the channel in %s", async (root) => {
    const there = server();
    const extension = ".gemini/extensions/dure-lifecycle-v2/gemini-extension.json";
    const paths = [extension, `.dure/accounts/gemini-work/${extension}`];
    for (const path of paths) there.file(path, "{}");
    there.file(`${root}/channels/dev/keep`, "dev");
    await there.remove();
    for (const path of paths) expect(existsSync(there.at(path)), path).toBe(true);
  });

  it("takes out what Dure put there and leaves everything else as it was", async () => {
    const there = server({ answers: {
      "phone_hub.devices": async () => ({ devices: there.asked.includes("phone_hub.disable") ? [] : [{ label: "Pixel" }, { label: "iPad" }] }),
      "phone_hub.disable": { untoldPhones: ["Pixel", "iPad"] },
    } });
    const { at, old, current, asked } = there;
    there.file(".dure/runtimes/mine/notes.txt", "mine");
    there.file(".dure/cursor-plugins/dure-lifecycle-v1/.cursor-plugin/plugin.json", "{}");
    there.file(".dure/managed-backend-hooks/cursor-plugins/dure-lifecycle-v1/.cursor-plugin/plugin.json", "{}");
    there.file(".dure/gemini-extensions/dure-lifecycle-v2/gemini-extension.json", "{}");
    there.file(".dure/managed-backend-hooks/gemini-extensions/dure-lifecycle-v2/gemini-extension.json", "{}");
    there.file(".gemini/extensions/dure-lifecycle-v1/gemini-extension.json", "{}");
    there.file(".gemini/extensions/dure-lifecycle-v2/.gemini-extension-install.json", "{}");
    there.file(".gemini/extensions/mine/gemini-extension.json", "{}");
    there.file(".cursor/mcp.json", '{"mcpServers":{"mine":{}}}');
    const mine = [
      ".config/systemd/user/dure-backend.service.d/mine.conf", ".dure/backend/application-state.sqlite3", "work/shop/file.txt",
      ".dure/runtimes/mine/notes.txt", ".cursor/mcp.json", ".gemini/extensions/mine/gemini-extension.json",
    ];

    const report = await there.remove({ stops: stopsDigest({ schedules: [], phones: ["iPad", "Pixel"], teams: [] }) });

    expect(there.steps).toEqual(["settings", "service", "phones", "backend", "files"]);
    expect(there.systemd).toEqual(["disable dure-backend.service", "daemon-reload"]);
    expect(report.releases.removed.map(({ id }) => id)).toEqual([old, current]);
    expect(report).toMatchObject({ phones: ["Pixel", "iPad"], untoldPhones: [], releases: { kept: [], changed: [], misplaced: [] } });
    expect(asked.indexOf("phone_hub.disable")).toBeLessThan(asked.indexOf("backend.shutdown"));
    for (const gone of ["hebbian-ide-cli", ".local/bin/dure", "dure-backend.service", "claude-code", "managed-", "dure-lifecycle", "cursor-plugins", "removal.json"]) {
      expect(there.left().filter((name) => name.includes(gone) && !name.includes("dure-backend.service.d"))).toEqual([]);
    }
    expect(lstatSync(at(".local/bin/hebbian-ide")).isSymbolicLink()).toBe(true);
    for (const path of mine) expect(existsSync(at(path))).toBe(true);
    // The folder Dure made for its plugins goes with them.
    expect(existsSync(at(".gemini/config/plugins"))).toBe(false);
    expect(existsSync(at(".dure/gemini-extensions"))).toBe(false);
    expect(JSON.parse(readFileSync(at(".claude.json"), "utf8"))).toEqual({ mcpServers: { mine: { command: "mine" } } });
    expect(JSON.parse(readFileSync(at(".gemini/settings.json"), "utf8"))).toEqual({ theme: "mine" });
  });

  const asRoot = process.getuid?.() === 0;
  it.each([
    ["an agent runs", { answers: { "sessions.list": agent } }, () => {}, "backend_remove_agents_running"],
    ["agents can't be listed", { answers: { "sessions.list": { ...sessions(), complete: false } } }, () => {}, "backend_remove_unknown"],
    ["schedules can't be listed", { answers: { "schedule.list": {} } }, () => {}, "backend_remove_unknown"],
    ["a schedule was made since the plan", { answers: { "schedule.list": { schemaVersion: 1, complete: true, schedules: [nightly] } } }, () => {},
      "backend_remove_changed"],
    ["a phone was paired since the plan", { answers: { "phone_hub.devices": { devices: [{ label: "New" }] } } }, () => {}, "backend_remove_changed"],
    ["it hosts a team", { answers: { "phone_hub.team_list": { organizations: [{ name: "Labs" }] } } }, () => {}, "backend_remove_team_hosted"],
    ["the Dure app was used there", {}, ({ at }) => mkdirSync(at(".local/share/io.hebbian.ade")), "backend_remove_app_installed"],
    ["settings can't be read", {}, ({ file }) => file(".codex/hooks.json", '{ "dure-orchestration'), "no code"],
    ["the older hook's file can't be read", {}, ({ file }) => file(".gemini/settings.json", '{ "dure checkpoint --hook-json'), "no code"],
    ["its data leads elsewhere", {}, ({ at }) => {
      rmSync(at(".dure/runtimes/claude-code"), { recursive: true });
      symlinkSync(at("work"), at(".dure/runtimes/claude-code"));
    }, "backend_remove_path_unsafe"],
    ["Cursor's plugin folder is a link", {}, ({ at, file }) => {
      file("work/cursor-plugins/plugin.json", "mine");
      symlinkSync(at("work/cursor-plugins"), at(".dure/cursor-plugins"));
    }, "backend_remove_path_unsafe"],
    ["a folder on the way is a link", {}, ({ at }) => {
      renameSync(at(".gemini/config"), at("elsewhere"));
      symlinkSync(at("elsewhere"), at(".gemini/config"));
    }, "backend_remove_path_unsafe"],
    ["its service is a folder", {}, ({ at }) => {
      unlinkSync(at(".config/systemd/user/dure-backend.service"));
      mkdirSync(at(".config/systemd/user/dure-backend.service"));
    }, "backend_remove_path_unsafe"],
    ["another backend runs", {}, () => {}, "backend_remove_changed", { generation: `local-v1-${"b".repeat(32)}` }],
    ["the backend doesn't answer", {}, ({ state }) => {
      state.runs = false;
    }, "backend_remove_backend_silent"],
    ["an older backend is in its way", {}, ({ file }) => file("previous", '{"state":"answers"}'), "backend_remove_older_in_way"],
    ["it can't be told whether one is", {}, ({ file }) => file("previous", "?"), "backend_remove_older_in_way"],
    ["what uses a release can't be read", {}, () => {}, "no code", { releases: { machineUse: () => {
      throw new Error("unreadable");
    } } }],
    ...(asRoot ? [] : [
      ["its commands' folder can't be changed", {}, ({ at }) => chmodSync(at(".local/bin"), 0o555), "backend_remove_path_readonly"],
      ["its service's folder can't be changed", {}, ({ at }) => chmodSync(at(".config/systemd/user"), 0o555), "backend_remove_path_readonly"],
    ]),
  ])("changes nothing when %s", async (_what, given, prepare, code, more) => {
    const there = server(given);
    prepare(there);
    const before = tree(there.home);
    const found = await codeOf(there.remove(more));
    expect(found).toBe(code);
    expect(there.steps).toEqual([]);
    expect(there.asked).not.toContain("backend.shutdown");
    expect(tree(there.home)).toEqual(before);
    for (const folder of [".local/bin", ".config/systemd/user"]) chmodSync(there.at(folder), 0o755);
  });

  it("holds the installer's lock from its first check, and says what to do about one that is left", async () => {
    const there = server();
    vi.spyOn(performance, "now").mockImplementation(() => (clock += 5_000));
    let clock = 0;
    const lock = acquireDureCliMutationLock(there.installRoot, 0);
    const before = tree(there.home);
    const error = await there.remove().catch((failure) => failure);
    expect(error.code).toBe("backend_remove_install_locked");
    expect(error.message).toContain(`delete the folder ${join(there.installRoot, ".mutation-lock")}, then try again`);
    expect(there.steps).toEqual([]);
    expect(tree(there.home)).toEqual(before);
    unlinkSync(lock.pathname);
    rmSync(lock.directory, { recursive: true });

    await there.remove({ onStep: () => expect(existsSync(join(there.installRoot, ".mutation-lock"))).toBe(true) });
    expect(existsSync(there.installRoot)).toBe(false);
  });

  it("keeps a release that a terminal runs on, with its name, and waits for none of its programs", async () => {
    const there = server();
    const waited = vi.fn(async () => {});
    const machineUse = () => ({ processes: { [there.old]: [7] }, sessions: { "0.2.4+c0ffee000000": ["s-1"] } });
    const { releases } = await there.remove({ releases: { machineUse }, wait: waited });
    expect(waited).not.toHaveBeenCalled();
    expect(releases.kept).toEqual([expect.objectContaining({
      id: there.old, uses: [{ use: "session", by: ["0.2.4+c0ffee000000"] }, { use: "process", by: [7] }],
    })]);
    expect(releases.removed.map(({ id }) => id)).toEqual([there.current]);
    expect(readdirSync(there.installRoot)).toEqual(["versions"]);
    expect(readdirSync(join(there.installRoot, "versions"))).toEqual([there.old]);
  });

  it("leaves no install behind where the release in use has to stay", async () => {
    const there = server({ sessions: { "0.2.5+c0ffee000000": ["s-1"] } });
    const { releases } = await there.remove();
    expect(releases.kept.map(({ id }) => id)).toEqual([there.current]);
    expect(readdirSync(there.installRoot)).toEqual(["versions"]);
  });

  it("waits for the backend's process, which ends a moment after its lock is free, and never for its own", async () => {
    const there = server();
    let looks = 0;
    const machineUse = () => ({
      processes: { [there.current]: [process.pid, ...(there.steps.includes("files") && (looks += 1) < 4 ? [1] : [])] }, sessions: {},
    });
    const { releases } = await there.remove({ releases: { machineUse } });
    expect(looks).toBeGreaterThan(3);
    expect(releases.removed).toHaveLength(2);
  });

  it("goes on while a plain terminal runs there, and where the server never had a phone hub", async () => {
    const absent = () => {
      throw Object.assign(new Error("the backend rejected the request"), { details: { code: "phone_hub_identity_absent" } });
    };
    const there = server({ answers: {
      "sessions.list": sessions(hmuxSession(1, { provider_id: "local-shell", health: "healthy" })),
      "phone_hub.disable": { home: "absent", untoldPhones: [] }, "phone_hub.devices": absent, "phone_hub.team_list": absent,
    } });
    expect(await there.remove()).toMatchObject({ phones: [], untoldPhones: [] });
    expect(existsSync(there.installRoot)).toBe(false);
  });

  it.each([
    ["an agent starts while the phones are told", { "sessions.list": (there) => (there.asked.includes("phone_hub.disable") ? agent : sessions()) },
      "backend_remove_agents_running"],
    ["an agent starts while the settings are changed", { "sessions.list": (there) => (there.steps.includes("service") ? agent : sessions()) },
      "backend_remove_agents_running"],
    ["a phone is paired once the others were told", { "phone_hub.devices": (there) =>
      ({ devices: there.asked.includes("phone_hub.disable") ? [{ label: "New" }] : [] }) }, "backend_remove_phone_added"],
    ["the server can't save that its phones are gone", { "phone_hub.disable": () => {
      throw Object.assign(new Error("the backend rejected the request"), { details: { code: "phone_hub_removal_unsaved" } });
    } }, "backend_remove_phones_unsaved"],
  ])("doesn't stop the backend when %s", async (what, answers, code) => {
    const there = server();
    for (const [operation, answer] of Object.entries(answers)) there.answers[operation] = () => answer(there);
    expect(await codeOf(there.remove())).toBe(code);
    // Seen before the phones are given up, where it could be.
    expect(there.asked.includes("phone_hub.disable")).toBe(!what.includes("while the settings"));
    expect(there.asked).not.toContain("backend.shutdown");
    expect(existsSync(there.at(".local/bin/dure"))).toBe(true);
    expect(existsSync(record(there))).toBe(false);
  });

  it("leaves the files while the backend holds its lock, and counts only a stop that it saw", async () => {
    const there = server();
    there.file("held");
    expect(await codeOf(there.remove())).toBe("backend_remove_still_runs");
    expect(there.steps.at(-1)).toBe("backend");
    expect(existsSync(there.at(".dure/runtimes/claude-code"))).toBe(true);
    // It ended some time later. Nobody knows what it ran until then.
    unlinkSync(there.at("held"));
    expect(await codeOf(there.remove())).toBe("backend_remove_backend_silent");
    expect(there.asked.filter((operation) => operation === "backend.shutdown")).toHaveLength(1);
    // Started again, it can say so itself.
    there.start();
    expect((await there.remove()).releases.removed).toHaveLength(2);
  });

  it("says that agents may be running when it was killed before the stop was seen", async () => {
    const there = server({ answers: { "backend.shutdown": () => {
      throw Object.assign(new Error("killed"), { killed: true });
    } } });
    // The backend never heard it, and ran on with a new agent until it crashed.
    there.file("held");
    await codeOf(there.remove());
    unlinkSync(there.at("held"));
    there.state.runs = false;
    expect(JSON.parse(readFileSync(record(there), "utf8"))).toMatchObject({ stopped: false });
    expect(await codeOf(there.remove())).toBe("backend_remove_backend_silent");
    expect(existsSync(there.at(".dure/runtimes/claude-code"))).toBe(true);
  });

  it("goes on after a stop that it saw, unless a backend has started since or is starting", async () => {
    const cutAtFiles = async () => {
      const there = server();
      await codeOf(there.remove({ onStep: (step) => {
        if (step === "files") throw new Error("killed");
      } }));
      expect(JSON.parse(readFileSync(record(there), "utf8"))).toMatchObject({ generation: GENERATION, stopped: true });
      return there;
    };
    const resumed = await cutAtFiles();
    expect((await resumed.remove()).releases.removed).toHaveLength(2);

    // It started at the same generation, ran an agent, and is silent now.
    const restarted = await cutAtFiles();
    restarted.start();
    restarted.state.runs = false;
    expect(await codeOf(restarted.remove())).toBe("backend_remove_backend_silent");
    // One holds its lock and hasn't said anything yet.
    const starting = await cutAtFiles();
    starting.file("held");
    expect(await codeOf(starting.remove())).toBe("backend_remove_backend_silent");
    // One answers again: what was written before says nothing of it.
    const answers = await cutAtFiles();
    answers.state.runs = true;
    answers.answers["sessions.list"] = agent;
    expect(await codeOf(answers.remove())).toBe("backend_remove_agents_running");
    expect(existsSync(record(answers))).toBe(false);
    // And the word of another backend's removal.
    const other = await cutAtFiles();
    writeFileSync(record(other), readFileSync(record(other), "utf8").replace(GENERATION, `local-v1-${"b".repeat(32)}`));
    expect(await codeOf(other.remove())).toBe("backend_remove_backend_silent");
    for (const there of [restarted, starting, answers, other]) {
      expect(existsSync(there.at(".dure/runtimes/claude-code"))).toBe(true);
    }
  });

  it("keeps any backend from starting, from its first question to its last file", async () => {
    const there = server();
    const gate = there.at(".dure/backend/backend.start.lock");
    const canStart = () => {
      try {
        holdFileLock(gate, { label: "x", timeoutMs: 0, busy: "busy" })();
        return true;
      } catch {
        return false;
      }
    };
    expect(canStart()).toBe(true);
    const seen = [];
    const deleteTree = (folder) => {
      seen.push(canStart());
      rmSync(folder, { recursive: true });
      return null;
    };
    await there.remove({ onStep: () => seen.push(canStart()), releases: { deleteTree } });
    expect(seen).toEqual([false, false, false, false, false, false, false]);
    expect(canStart()).toBe(true);

    const starting = server();
    const open = holdFileLock(starting.at(".dure/backend/backend.start.lock"), { label: "x", timeoutMs: 0, busy: "busy" });
    const before = tree(starting.home);
    expect(await codeOf(starting.remove({ startGateMs: 0 }))).toBe("backend_remove_starting");
    expect(tree(starting.home)).toEqual(before);
    open();
  });

  it.runIf(process.platform === "linux")("changes nothing where nothing can keep a backend from starting", async () => {
    const there = server();
    const before = tree(there.home);
    vi.stubEnv("PATH", "/nowhere");
    expect(await codeOf(there.remove())).toBe("backend_remove_unknown");
    expect(tree(there.home)).toEqual(before);
  });

  it("is for a Linux server only, wherever else Dure can tell what uses a release", async () => {
    const there = server();
    const before = there.left();
    expect(await codeOf(there.remove({ platform: "darwin" }))).toBe("backend_remove_host_unsupported");
    expect(there.left()).toEqual(before);
    expect(there.state.runs).toBe(true);
  });

  it("says where to see the process to end when the backend hangs", async () => {
    const there = server();
    there.file("held");
    const error = await there.remove({ onStep: (step) => {
      if (step === "backend") there.file("previous", '{"state":"hung","process":"linux-proc-start-v2:7:1"}');
    } }).catch((failure) => failure);
    expect(error.code).toBe("backend_remove_still_runs");
    expect(error.message).toContain("It hung. dure backend previous on that server shows its process");
    expect(existsSync(there.at(".dure/runtimes/claude-code"))).toBe(true);
  });

  it("takes the lock's word for the end, also where the answer to the request never came", async () => {
    const there = server({ answers: { "backend.shutdown": () => {
      throw Object.assign(new Error("no answer"), { code: "backend_transport_timeout" });
    } } });
    expect((await there.remove()).releases.removed).toHaveLength(2);
    // And no answer's word for it while the lock is held.
    const held = server();
    held.file("held");
    expect(await codeOf(held.remove())).toBe("backend_remove_still_runs");
  });

  it("deletes only the folder in Dure's home that it knows by name", async () => {
    const there = server();
    there.file(".dure/managed-later/needed.txt", "keep");
    await there.remove();
    expect(readFileSync(there.at(".dure/managed-later/needed.txt"), "utf8")).toBe("keep");
    expect(there.left().filter((name) => /managed-(backend-hooks|claude)/.test(name))).toEqual([]);
  });

  it("deletes nothing behind a link in the install's own folder", async () => {
    const there = server();
    for (const [folder, name] of [["bin", "dure"], ["launcher", "dure.mjs"]]) {
      rmSync(join(there.installRoot, folder), { recursive: true });
      there.file(`mine-${folder}/${name}`, "mine");
      symlinkSync(there.at(`mine-${folder}`), join(there.installRoot, folder));
    }
    await there.remove();
    expect(readFileSync(there.at("mine-bin/dure"), "utf8")).toBe("mine");
    expect(readFileSync(there.at("mine-launcher/dure.mjs"), "utf8")).toBe("mine");
  });

  it("looks at each file again right before it goes", async () => {
    const there = server();
    const { at } = there;
    const onStep = (step) => {
      if (step !== "files") return;
      unlinkSync(at(".local/bin/dure"));
      there.file(".local/bin/dure", "mine");
    };
    expect(await codeOf(there.remove({ onStep }))).toBe("backend_remove_path_unsafe");
    expect(readFileSync(at(".local/bin/dure"), "utf8")).toBe("mine");
    rmSync(at(".local/bin/dure"));

    renameSync(at(".gemini/config"), at("elsewhere"));
    symlinkSync(at("elsewhere"), at(".gemini/config"));
    expect(await codeOf(there.remove())).toBe("backend_remove_path_unsafe");
    expect(existsSync(at("elsewhere/plugins/dure-lifecycle-v2/plugin.json"))).toBe(true);
  });

  it.each(["old", "current"])("names what couldn't be deleted of the %s release, and goes on with it the next time", async (which) => {
    const there = server();
    let stuck = true;
    const deleteTree = (folder) => {
      if (stuck && folder.includes(there[which])) return "EPERM";
      rmSync(folder, { recursive: true });
      return null;
    };
    const error = await there.remove({ releases: { deleteTree } }).catch((failure) => failure);
    expect(error.code).toBe("backend_remove_files_left");
    expect(error.message).toContain(`.gone.${there[which]}.`);
    expect(JSON.parse(readFileSync(record(there), "utf8"))).toMatchObject({ generation: GENERATION, stopped: true });
    // While another release is left, the one in use works on.
    expect(existsSync(join(there.installRoot, "current/bin/dure.mjs"))).toBe(which === "old");
    stuck = false;
    if (which === "current") return;
    await there.remove();
    expect(existsSync(there.installRoot)).toBe(false);
    expect(existsSync(record(there))).toBe(false);
  });

  it("stops before its next step when nobody hears it any more, until the backend has stopped", async () => {
    for (const [lostAt, ran] of [["settings", ["settings"]], ["phones", ["settings", "service", "phones"]], ["files", ["settings", "service", "phones", "backend", "files"]]]) {
      const there = server();
      const voice = removalVoice({ on: () => {}, write: (line, done) => done(line.includes(`"${lostAt}"`) ? new Error("EPIPE") : undefined) });
      const code = await codeOf(there.remove({ onStep: voice.onStep }));
      expect(there.steps).toEqual(ran);
      expect(code).toBe(lostAt === "files" ? null : "backend_remove_connection_lost");
      expect(there.asked.includes("backend.shutdown")).toBe(lostAt === "files");
    }
  });
});
