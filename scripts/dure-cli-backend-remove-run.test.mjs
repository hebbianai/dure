import fs, { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, readlinkSync, realpathSync, renameSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it, onTestFinished, vi } from "vitest";
import { BOOT_SERVICE_SCRIPT } from "../cli/lib/backend-boot-service.mjs";
import { HOST_LEFTOVERS_SCRIPT, hostRemoveScript } from "../cli/lib/backend-remove-host.mjs";
import { formatBackendRemoved, removalToken, removeBackend } from "../cli/lib/backend-remove-run.mjs";
import { backendRemoveErrorReport, formatBackendRemovalPlan } from "../cli/lib/backend-remove.mjs";
import { persistProfile, pinKnownHosts, removeSshProfile } from "../cli/lib/backend-profile-files.mjs";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";
import { stopsDigest } from "../cli/lib/backend-stops.mjs";
import { mutateOrchestrationIntegrations } from "../cli/lib/orchestration-integration.mjs";
import { removalServer, removingComputer, tree } from "./lib/backend-removal-rig.mjs";
import { computerOf, FACTS, GENERATION, RELEASE, success } from "./lib/backend-remove-server.mjs";
import { writeInstalledRelease } from "./lib/installed-release-fixture.mjs";

const CLI = fileURLToPath(new URL("../cli/dure.mjs", import.meta.url));
const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});
const codeOf = (attempt) => attempt.then(() => null, ({ code }) => code);

const lines = (...said) => `${said.map((line) => JSON.stringify(line)).join("\n")}\n`;
const step = (name) => ({ kind: "dure.backend.remove_here.step", step: name });
const REPORT = {
  kind: "dure.backend.remove_here",
  releases: {
    removed: [{ id: RELEASE, bytes: 1 }], changed: ["0.2.2+changed"], unfinished: [],
    misplaced: [{ id: "0.2.0+x", path: "/home/dure/.remove.0.2.0+x.0a1b2c3d", reason: null }],
    kept: [
      { id: "0.2.1+old", folder: "/home/dure/versions/0.2.1+old", uses: [{ use: "session", by: ["0.2.1+aa"] }] },
      { id: "0.2.2+changed", folder: "/home/dure/versions/0.2.2+changed", uses: [] },
    ],
  },
  phones: ["Pixel", "iPad"], untoldPhones: ["iPad"],
};
const DONE = success(lines(step("settings"), step("files"), REPORT));
const profilesOf = (root) => JSON.parse(readFileSync(join(root, "backend-profiles.json"), "utf8")).profiles.map(({ id }) => id);

/** A computer that has looked at the plan, with the token it got. */
async function looked(server = {}) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "dure-remove-run-")));
  roots.push(root);
  const there = computerOf(root, { run: () => DONE, ...server });
  const plan = await there.plan();
  return { ...there, plan, token: removalToken(plan), remove: (token, more = {}) =>
    removeBackend({ profileId: "build", token }, { ...there.given, ...more }) };
}

describe("carrying out the plan for removing a backend", () => {
  it("removes what the plan showed, then this computer's profiles for that server, and says what stays", async () => {
    const { root, asked, remove, token, plan } = await looked();
    expect(formatBackendRemovalPlan({ ...plan, token })).toContain(`dure backend remove build --plan ${token}`);

    const report = await remove(token);

    const script = hostRemoveScript(GENERATION, stopsDigest({ schedules: [], phones: [], teams: [] }));
    expect(asked.filter((entry) => entry === script)).toHaveLength(1);
    expect(profilesOf(root)).toEqual(["other"]);
    expect(report).toMatchObject({
      kind: "dure.backend.remove.done", removed: { releases: [RELEASE], profiles: ["build", "build-2"] }, profilesLeft: [],
      phones: ["Pixel", "iPad"], untoldPhones: ["iPad"], keeps: { data: "/home/dure/.dure" },
    });
    const text = formatBackendRemoved(report);
    expect(text).toContain("Sign-ins and history stay in /home/dure/.dure on the server.");
    expect(text).toContain("Dure 0.2.1+old stays: a terminal there runs on it. Delete /home/dure/versions/0.2.1+old once that has ended.");
    expect(text).toContain("Dure 0.2.2+changed stays: its files changed since Dure installed it.");
    expect(text.match(/0\.2\.2\+changed/g)).toHaveLength(1);
    expect(text).toContain("/home/dure/.remove.0.2.0+x.0a1b2c3d stays: something there uses it. Delete it once that has ended.");
    expect(text).toContain("Not told yet, so they show it as unreachable until it's removed there: iPad.");
  });

  it("takes a token once, for ten minutes, and only for the plan it came with", async () => {
    const { root, asked, remove, token } = await looked({ run: () => ({ kind: "nonzero", code: 75, stdout: Buffer.from("") }) });
    const minutes = (count) => ({ now: Date.now() + count * 60_000 });
    expect(await codeOf(remove("build"))).toBe("backend_remove_token_invalid");
    expect(await codeOf(remove(token, minutes(11)))).toBe("backend_remove_token_expired");
    expect(await codeOf(remove(token, minutes(-1)))).toBe("backend_remove_token_expired");
    const other = `${token.slice(0, -1)}${token.endsWith("0") ? "1" : "0"}`;
    expect(await codeOf(remove(other))).toBe("backend_remove_plan_changed");
    expect(asked.some((entry) => entry.startsWith("# dure-backend-remove run"))).toBe(false);
    expect(await codeOf(remove(token))).toBe("backend_remove_host_busy");
    expect(await codeOf(remove(token))).toBe("backend_remove_token_spent");
    await expect(remove(token)).rejects.toThrow(/dure backend remove build$/);
    expect(profilesOf(root)).toEqual(["other", "build", "build-2"]);
    // The files of tokens that don't hold any more go with the next one.
    await codeOf(remove(token, minutes(5)));
    expect(readdirSync(join(root, "backend-removals")).sort()).toEqual([token, other].sort());
  });

  const kept = { name: "0.2.1+old", bytes: 1, uses: [{ use: "session", by: ["s-1"] }], changed: false };
  it.each([
    ["an agent started", (plan) => ({ stops: { ...plan.stops, agents: [{ sessionId: "s-1" }] } })],
    ["a phone was paired", (plan) => ({ stops: { ...plan.stops, phones: ["Pixel"] } })],
    ["a schedule was made", (plan) => ({ stops: { ...plan.stops, schedules: ["nightly"] } })],
    ["the profile reaches another server", () => ({ destination: "dure@other.example.test:22" })],
    ["another backend runs there", () => ({ generation: `local-v1-${"b".repeat(32)}` })],
    ["another release would go", (plan) => ({ removes: { ...plan.removes, releases: [...plan.removes.releases, { name: "0.2.1+old" }] } })],
    ["a command would go", (plan) => ({ removes: { ...plan.removes, commands: ["dure", "hebbian-ide"] } })],
    ["a release would stay", (plan) => ({ keeps: { ...plan.keeps, releases: [kept] } })],
    ["another profile here would go", (plan) => ({ here: { profiles: [...plan.here.profiles, "build-3"] } })],
  ])("has another token once %s", async (_what, change) => {
    const { plan, token } = await looked();
    const now = Number.parseInt(token.split("-")[0], 36) - 10 * 60_000;
    expect(removalToken(plan, now)).toBe(token);
    expect(removalToken({ ...plan, ...change(plan) }, now)).not.toBe(token);
    expect(removalToken({ ...plan, refusal: { code: "x" } }, now)).toBeNull();
  });

  it("keeps its token when only sizes differ, and what runs at the moment", async () => {
    const { plan, token } = await looked();
    const now = Number.parseInt(token.split("-")[0], 36) - 10 * 60_000;
    const releases = plan.removes.releases.map((release) => ({ ...release, bytes: 7, processes: 3 }));
    const keeps = { ...plan.keeps, data: { ...plan.keeps.data, bytes: 7 } };
    expect(removalToken({ ...plan, keeps, removes: { ...plan.removes, releases, chatRuntime: { bytes: 7 } } }, now)).toBe(token);
  });

  it("says when the server refused before anything changed, and when it stopped halfway", async () => {
    const why = { kind: "dure.backend.remove_here.error", error: { code: "backend_remove_path_unsafe", message: "~/.dure/runtimes is a link" } };
    const answer = (...said) => ({ run: () => ({ kind: "nonzero", code: 1, stdout: Buffer.from(lines(...said)) }) });
    const refused = await looked(answer(why));
    const error = await refused.remove(refused.token).catch((failure) => failure);
    expect(error).toMatchObject({ code: "backend_remove_refused", reason: "backend_remove_path_unsafe" });
    expect(error.message).toBe("the server refused, and nothing was removed (~/.dure/runtimes is a link)");
    const halfway = await looked(answer(step("settings"), step("service"), why));
    expect(await halfway.remove(halfway.token).catch((failure) => failure)).toMatchObject({ code: "backend_remove_stopped", step: "service" });
    expect(profilesOf(halfway.root)).toContain("build");
  });

  it("says what the backend has lost by the step the removal stopped at, and how to keep it", async () => {
    const stoppedAt = async (last, answers = { "phone_hub.devices": { schemaVersion: 1, devices: [{ deviceId: "d1", label: "Pixel" }] } }) => {
      const run = () => ({ kind: "nonzero", code: 255, stdout: Buffer.from(lines(step(last))) });
      const { remove, token } = await looked({ run, answers });
      return (await remove(token).catch((failure) => failure)).message.split(". Its backend may still run, but it ")[1] ?? null;
    };
    const entries = "has lost Dure's entries in Claude's and Codex's settings";
    const install = "on that server, dure integration install --global --approve-global-config";
    expect(await stoppedAt("settings")).toBe(`${entries}. To keep it after all: ${install}`);
    expect(await stoppedAt("service")).toBe(
      `no longer starts with the server and ${entries}. To keep it after all: dure backend update build; ${install}`);
    for (const last of ["phones", "backend"]) {
      expect(await stoppedAt(last)).toBe(
        `no longer starts with the server, ${entries}, and may have given up its phones. ` +
        `To keep it after all: dure backend update build; ${install}; pair its phones again`);
    }
    expect(await stoppedAt("backend", {})).not.toContain("phones");
    expect(await stoppedAt("files")).toBe(null);
  });

  it("tells each step as it comes, and keeps what was lost with the commands that bring it back", async () => {
    const steps = [];
    const { remove, token } = await looked({ run: (_script, { onStdout }) => {
      const said = lines(step("settings"), step("service"), step("later"), { kind: "another" }, step("phones"));
      // A line can come in pieces, and two at once.
      for (const piece of [said.slice(0, 30), said.slice(30, 200), said.slice(200)]) {
        onStdout(Buffer.from(piece));
        steps.push("|");
      }
      return { kind: "nonzero", code: 255, stdout: Buffer.from(said) };
    } });
    const error = await remove(token, { onStep: (name) => steps.push(name) }).catch((failure) => failure);
    expect(steps.filter((name) => name !== "|")).toEqual(["settings", "service", "phones"]);
    expect(steps.at(0)).toBe("|");
    expect(steps.indexOf("settings")).toBeLessThan(steps.lastIndexOf("|") - 1);
    expect(backendRemoveErrorReport(error).error).toMatchObject({ code: "backend_remove_stopped", step: "phones", lost: [
      { what: "service", command: "dure backend update build" },
      { what: "settings", command: "dure integration install --global --approve-global-config", there: true },
    ] });
  });

  it("finishes where one of the profiles is gone here already", async () => {
    const { root, remove, token } = await looked({ run: () => {
      removeSshProfile("build", { environment: { DURE_HOME: root } });
      return DONE;
    } });
    expect(await remove(token)).toMatchObject({ removed: { profiles: ["build", "build-2"] }, profilesLeft: [] });
    expect(profilesOf(root)).toEqual(["other"]);
  });

  it("keeps a profile reused for another server while removal runs", async () => {
    const knownHosts = "new.example.test ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAInew\n";
    const { root, remove, token } = await looked({ run: async () => {
      removeSshProfile("build-2", { environment: { DURE_HOME: root } });
      const replacement = sshBackendProfile({ id: "build-2", host: "new.example.test" });
      await persistProfile(root, join(root, "backend-profiles.json"), replacement, {
        hostId: "host.new", knownHosts, pin: (path) => pinKnownHosts(path, knownHosts, () => {}),
      });
      return DONE;
    } });

    const report = await remove(token);
    expect(profilesOf(root)).toEqual(["other", "build-2"]);
    expect(readFileSync(join(root, "backend-ssh", "build-2.known_hosts"), "utf8")).toBe(knownHosts);
    expect(report).toMatchObject({ removed: { profiles: ["build"] }, profilesLeft: ["build-2"] });
    expect(formatBackendRemoved(report)).toContain("dure profiles show build-2 --json");
  });

  it("doesn't take a silent backend for a stopped one, whatever an old record says", async () => {
    const silent = { "backend.ping": { refused: "backend_unavailable" } };
    const facts = (line) => ({ answers: silent, facts: FACTS.replace("read=all", `${line}read=all`) });
    for (const line of ["", `removal=stopped local-v1-${"b".repeat(32)}\n`]) {
      const { plan } = await looked(facts(line));
      expect(plan.refusal.code).toBe("backend_remove_backend_silent");
      expect(plan.refusal.message).toContain("agents may be running there");
    }
    const { plan: hung } = await looked(facts(`removal=waits ${GENERATION}\n`));
    expect(hung.refusal.code).toBe("backend_remove_hung");
    expect(hung.refusal.message).toContain("agents may be running");
    expect(hung.stops.agents).toBeNull();
    const { plan: stopped } = await looked(facts(`removal=stopped ${GENERATION}\n`));
    expect(stopped).toMatchObject({ refusal: null, continues: "rest", stops: { agents: [] } });
    // And with a link on the way, it says so at once.
    const { plan: linked } = await looked({ facts: FACTS.replace("read=all", "linked=~/.config\nread=all") });
    expect(linked.refusal).toMatchObject({ code: "backend_remove_folder_linked", message: expect.stringContaining("(~/.config)") });
  });
});

describe.skipIf(process.platform === "win32")("a removal, from the plan to the last file", () => {
  const killed = () => Object.assign(new Error("killed"), { killed: true });
  /** A server, with what `prepare` puts there, and a computer whose first
   * removal is cut off where `cut` says. */
  function pair({ server = {}, prepare = () => {}, cut = () => ({}) } = {}) {
    const there = removalServer(roots, server);
    prepare(there);
    const removal = cut(there);
    const computer = removingComputer(roots, there, { removal });
    return { there, computer, heal: () => {
      for (const key of Object.keys(removal)) delete removal[key];
    } };
  }
  const isOwn = (there, folder) => folder.includes(there.current);
  const root = (there) => (existsSync(there.installRoot) ? readdirSync(there.installRoot).sort() : null);

  it("goes through, for a first and a second computer", async () => {
    const { there, computer } = pair();
    const second = removingComputer(roots, there);
    const report = await computer.again();
    expect(report.kind).toBe("dure.backend.remove.done");
    expect(computer.profiles()).toEqual(["other"]);
    expect(root(there)).toBeNull();
    expect((await second.plan()).refusal.code).toBe("backend_remove_nothing_there");
  });

  it("tells a second computer that nothing is there any more, also where a release stays", async () => {
    const { there, computer } = pair({ server: { sessions: { "0.2.5+c0ffee000000": ["s-1"] } } });
    const second = removingComputer(roots, there);
    const report = await computer.again();
    expect(report.keeps.releases.map(({ name }) => name)).toEqual([there.current]);
    expect(root(there)).toEqual(["versions"]);
    expect((await second.plan()).refusal.code).toBe("backend_remove_nothing_there");
  });

  const STAYS = { "0.2.4+c0ffee000000": ["s-1"] };
  /** Cuts off in the deletion of the release in use: before it, or with part of
   * it gone, or right after it. */
  const inOwn = (when) => (there) => ({ releases: { deleteTree: (folder) => {
    if (isOwn(there, folder)) {
      if (when === "half") rmSync(join(folder, "bin"), { recursive: true });
      if (when === "after") rmSync(folder, { recursive: true });
      throw killed();
    }
    rmSync(folder, { recursive: true });
    return null;
  } } });
  /** Cuts off when the release in use is out of its place and nobody has looked
   * yet whether something uses it. */
  const whileMoved = (there) => ({ releases: { machineUse: (program) => {
    if (program.includes(".aside.")) throw killed();
    return there.machineUse();
  } } });
  it.each([
    ["before its own release is deleted", {}, inOwn("before"), "files"],
    ["with half of its own release gone", {}, inOwn("half"), "files"],
    ["right after its own release is gone", {}, inOwn("after"), "files"],
    ["while its own release is out of its place", {}, whileMoved, "rest"],
    ["with half of it gone and an older release in use", { server: { sessions: STAYS } }, inOwn("half"), "files"],
    ["right after, and an older release in use", { server: { sessions: STAYS } }, inOwn("after"), "files"],
    ["while it is out of its place and an older release in use", { server: { sessions: STAYS } }, whileMoved, "rest"],
    ["with half of it gone and a folder of the person's there", {
      prepare: (there) => there.file(".local/share/hebbian-ide-cli/versions/notes/mine.txt", "mine"),
    }, inOwn("half"), "files"],
  ])("can be finished when it was cut off %s", async (_when, given, cut, continues) => {
    const { there, computer, heal } = pair({ ...given, cut });
    expect((await computer.again().catch((failure) => failure)).code).toBe("backend_remove_stopped");
    expect(computer.profiles()).toContain("build");
    heal();

    const plan = await computer.plan();
    expect(plan).toMatchObject({ refusal: null, continues });
    expect(formatBackendRemovalPlan(plan)).toContain("An earlier removal stopped halfway.");
    const inUse = Boolean(given.server);
    const mine = Boolean(given.prepare);
    // What still runs stays, and the plan never says that it goes.
    if (inUse) {
      expect(plan.removes.releases.concat(plan.removes.leftovers).map(({ name }) => name)).not.toContain(there.old);
      expect(plan.keeps.releases.map(({ name }) => name)).toContain(there.old);
    }
    const report = await computer.carryOut(plan.token);
    expect(report.kind).toBe("dure.backend.remove.done");
    expect(computer.profiles()).toEqual(["other"]);
    expect(root(there)).toEqual(inUse || mine ? ["versions"] : null);
    if (inUse) {
      expect(readdirSync(join(there.installRoot, "versions"))).toEqual([there.old]);
      expect(formatBackendRemoved(report)).toContain(`Dure ${there.old} stays: `);
    }
    if (mine) expect(readdirSync(join(there.installRoot, "versions"))).toEqual(["notes"]);
    expect(readdirSync(there.at(".dure/backend"))).not.toContain("removal.json");
    expect((await removingComputer(roots, there).plan()).refusal.code).toBe("backend_remove_nothing_there");
  });

  it("never deletes what an earlier cleanup left and a terminal runs on, with nothing there to ask", async () => {
    const left = (there) => `.remove.${there.earlier}.0a1b2c3d`;
    const { there, computer, heal } = pair({
      server: { sessions: { "0.2.3+c0ffee000000": ["s-1"] } },
      prepare: (it) => {
        it.earlier = writeInstalledRelease(it.installRoot, "0.2.3");
        renameSync(join(it.installRoot, "versions", it.earlier), join(it.installRoot, left(it)));
      },
      cut: inOwn("half"),
    });
    await computer.again().catch(() => {});
    heal();
    // And one that was set aside whole.
    const aside = `0.2.2+${"a".repeat(16)}`;
    mkdirSync(join(there.installRoot, `.aside.${aside}.0a1b2c3d`));
    const plan = await computer.plan();
    expect(plan.keeps.releases.map(({ name }) => name).sort()).toEqual([aside, there.earlier]);
    expect(plan.removes.leftovers.map(({ name }) => name)).toEqual([there.current]);
    await computer.carryOut(plan.token);
    expect(root(there)).toEqual([`.aside.${aside}.0a1b2c3d`, left(there)]);
  });

  it("deletes only what a removal had marked, behind no link, and keeps its record until that is done", async () => {
    const { there, computer, heal } = pair({ cut: inOwn("half") });
    await computer.again().catch(() => {});
    heal();
    const at = (name) => join(there.installRoot, name);
    const [marked] = root(there).filter((name) => name.startsWith(".gone."));
    const strange = [".gone.notes", `.gone.${RELEASE}.zzzzzzzz`, ".gone.a b.0a1b2c3d", `.gone.${RELEASE}.11111111`, ".gone.44444444"];
    for (const name of strange.slice(0, 3)) mkdirSync(at(name));
    symlinkSync(there.at("work"), at(strange[3]));
    const before = tree(there.at("work"));
    expect(there.sh(HOST_LEFTOVERS_SCRIPT, "/bin/bash").status).toBe(0);
    expect(root(there)).toEqual(strange.slice(0, 4).sort());
    expect(tree(there.at("work"))).toEqual(before);
    expect(existsSync(at(marked))).toBe(false);
  });

  const atFiles = () => ({ onStep: (step) => {
    if (step === "files") throw killed();
  } });

  it("counts only a stop that was seen, of a backend that hasn't started since", async () => {
    const { there, computer, heal } = pair({ cut: atFiles });
    await computer.again().catch(() => {});
    heal();
    expect((await computer.plan()).continues).toBe("rest");
    // One that is starting right now holds its lock already.
    there.file("held");
    expect((await computer.plan()).refusal.code).toBe("backend_remove_backend_silent");
    rmSync(there.at("held"));
    there.start();
    there.state.runs = false;
    const { refusal, stops } = await computer.plan();
    expect(refusal.code).toBe("backend_remove_backend_silent");
    expect(stops.agents).toBeNull();

    // Told to stop, and nobody saw whether it did: it may have run on.
    const record = there.at(".dure/backend/removal.json");
    const told = readFileSync(record, "utf8")
      .replace(/"descriptor":"[^"]*","stopped":true/, `"descriptor":"${stampOf(there.at(".dure/backend/control-plane.json"))}","stopped":false`);
    writeFileSync(record, told);
    expect((await computer.plan()).refusal.code).toBe("backend_remove_backend_silent");
    there.file("held");
    expect((await computer.plan()).refusal.code).toBe("backend_remove_hung");
  });
  const stampOf = (path) => {
    const { ino, ctimeMs } = statSync(path);
    return `${ino}:${Math.floor(ctimeMs / 1000)}`;
  };

  /** Runs `work` in a process that dies right before its `at`th change to a
   * file: none of its own code changes anything after that. Answers whether it
   * got that far. */
  async function dyingAt(at, work) {
    const changes = ["renameSync", "rmSync", "unlinkSync", "rmdirSync", "writeFileSync", "mkdirSync", "openSync"];
    const whole = Object.fromEntries(changes.map((name) => [name, fs[name]]));
    let count = 0;
    for (const name of changes) {
      fs[name] = (...args) => {
        const isChange = name !== "openSync" || (typeof args[1] === "string" && /[wa+]/.test(args[1]));
        if (isChange) count += 1;
        if (count >= at) throw Object.assign(new Error("killed"), { killed: true });
        return whole[name](...args);
      };
    }
    syncBuiltinESMExports();
    try {
      await work().catch(() => {});
    } finally {
      Object.assign(fs, whole);
      syncBuiltinESMExports();
    }
    return count >= at;
  }

  it("ends well after a death before any change to a file, with a terminal on an older release", async () => {
    // Waiting for the disk would take most of the time, and isn't the point here.
    const whole = fs.fsyncSync;
    fs.fsyncSync = () => {};
    syncBuiltinESMExports();
    onTestFinished(() => {
      fs.fsyncSync = whole;
      syncBuiltinESMExports();
    });
    let inTheEnd = 0;
    // Each one from the stop on, and one in five before it.
    for (let at = 1, next = 5; ; at += next) {
      const { there, computer } = pair({ server: { sessions: STAYS } });
      // Dead before it could write its record, or after: a lock it held is free.
      const died = await dyingAt(at, () => there.remove());
      if (!died) break;
      next = there.steps.includes("backend") ? 1 : 5;
      inTheEnd += there.steps.includes("files") ? 1 : 0;
      for (const name of readdirSync(there.home, { recursive: true }).map(String).filter((path) => /mutation-lock\/owner-/.test(path))) {
        const lock = JSON.parse(readFileSync(there.at(name), "utf8"));
        // The process of this test lives on; the one that died doesn't.
        writeFileSync(there.at(name), JSON.stringify({ ...lock, pid: 2 ** 22 + 1 }));
      }
      for (const name of readdirSync(there.home, { recursive: true }).map(String).filter((path) => path.endsWith(".claude.json.lock"))) {
        fs.utimesSync(there.at(name), 1, 1); // It died a while ago.
      }
      let plan = await computer.plan();
      if (plan.refusal?.code === "backend_remove_backend_silent") {
        // As it says: dure backend update starts it again.
        there.start();
        plan = await computer.plan();
      }
      if (plan.refusal?.code !== "backend_remove_nothing_there") {
        expect([at, plan.refusal]).toEqual([at, null]);
        let clock = 0;
        const now = vi.spyOn(performance, "now").mockImplementation(() => (clock += 5_000));
        let ended = await computer.carryOut(plan.token).catch((failure) => failure);
        now.mockRestore();
        if (ended.reason === "backend_remove_install_locked") {
          // It died before it could say whose lock it is: a person is told.
          const lock = join(there.installRoot, ".mutation-lock");
          expect(ended.message).toContain(`delete the folder ${lock}, then try again`);
          rmSync(lock, { recursive: true });
          ended = await computer.again();
        }
        const claudes = join(there.home, ".claude.json.lock");
        if (ended.kind === undefined && fs.existsSync(claudes)) {
          // It died holding Claude's lock, which only Claude or a person removes.
          expect(ended.message).toContain(`delete the folder ${claudes}, then try again`);
          fs.rmdirSync(claudes);
          ended = await computer.again();
        }
        expect([at, ended.kind, ended.message]).toEqual([at, "dure.backend.remove.done", undefined]);
      }
      expect([at, root(there)]).toEqual([at, ["versions"]]);
      expect(readdirSync(join(there.installRoot, "versions"))).toEqual([there.old]);
      expect(there.left().filter((name) => /claude-code|managed-|dure-backend\.service$|\.local\/bin\/dure$/.test(name))).toEqual([]);
      expect(readFileSync(there.at("work/shop/file.txt"), "utf8")).toBe("mine");
    }
    expect(inTheEnd).toBeGreaterThan(15);
  }, 120_000);

  it("can be undone with the two commands it names, while its backend still runs", async () => {
    const { there, computer } = pair({ cut: () => ({ onStep: (step) => {
      if (step === "phones") throw killed();
    } }) });
    const unit = ".config/systemd/user/dure-backend.service";
    const enabled = ".config/systemd/user/default.target.wants/dure-backend.service";
    const settings = [".claude.json", ".claude/settings.json", ".codex/hooks.json", ".codex/config.toml"];
    const contents = () => settings.map((path) => readFileSync(there.at(path), "utf8"));
    // As an update leaves it, which writes the service each time.
    there.file("stand-ins/systemctl", '#!/bin/sh\ncase "$*" in *is-system-running*) echo running;; esac\n', 0o755);
    there.sh(BOOT_SERVICE_SCRIPT);
    const before = [contents(), readFileSync(there.at(unit), "utf8")];

    const error = await computer.again().catch((failure) => failure);
    expect(error.message).toContain("To keep it after all: dure backend update build; on that server, " +
      "dure integration install --global --approve-global-config");
    expect(there.state.runs).toBe(true);
    expect(existsSync(there.at(unit))).toBe(false);
    expect(contents().join()).not.toContain("dure-orchestration");

    // What dure backend update runs there for the start at boot, and the install.
    there.sh(BOOT_SERVICE_SCRIPT);
    mutateOrchestrationIntegrations({
      action: "install", cliScriptPath: CLI, channel: "test", homeDirectory: there.home, global: true, approval: true,
    });
    expect([contents(), readFileSync(there.at(unit), "utf8")]).toEqual(before);
    expect(readlinkSync(there.at(enabled))).toBe("../dure-backend.service");
  });

  it("names the copy of Codex's settings that it makes itself where an older Dure made none", async () => {
    const { there, computer } = pair();
    const copies = () => readdirSync(there.at(".codex")).filter((name) => name.includes(".before-dure-"));
    for (const name of copies()) rmSync(there.at(join(".codex", name)));
    const asItWas = readFileSync(there.at(".codex/config.toml"), "utf8");
    expect(asItWas).toContain("dure-orchestration");
    expect((await computer.plan()).keeps.settingsCopies).toEqual([]);

    const report = await computer.again();

    expect(report.keeps.settingsCopies).toEqual(copies().map((name) => `~/.codex/${name}`));
    expect(copies()).toHaveLength(1);
    expect(readFileSync(there.at(join(".codex", copies()[0])), "utf8")).toBe(asItWas);
    expect(formatBackendRemoved(report)).toContain(
      `Your settings as they were before Dure changed them stay in ~/.codex/${copies()[0]}.`);
  });

  it.each(["the removal", "the finishing script", "a person"])("is through when %s took the last folder and only its record is left", async (who) => {
    const { there, computer, heal } = pair({ cut: inOwn("after") });
    await computer.again().catch(() => {});
    heal();
    const record = there.at(".dure/backend/removal.json");
    if (who === "the finishing script") {
      const kept = readFileSync(record);
      expect(there.sh(HOST_LEFTOVERS_SCRIPT).status).toBe(0);
      writeFileSync(record, kept);
    } else {
      rmSync(there.installRoot, { recursive: true });
    }
    const plan = await computer.plan();
    expect(plan).toMatchObject({ refusal: null, continues: "files" });
    expect(formatBackendRemovalPlan(plan)).not.toContain("too old to tell");
    expect((await computer.again()).kind).toBe("dure.backend.remove.done");
    expect(computer.profiles()).toEqual(["other"]);
    expect(existsSync(record)).toBe(false);
  });

  it("asks for a release when the one that had more to do went missing", async () => {
    const { there, computer, heal } = pair({ cut: atFiles });
    await computer.again().catch(() => {});
    heal();
    rmSync(join(there.installRoot, "versions", there.current), { recursive: true });
    const plan = await computer.plan();
    expect(plan.refusal.code).toBe("backend_remove_release_broken");
    expect(plan.refusal.message).toContain("dure backend update build puts one there");
    expect(plan.token).toBeNull();
  });

  it("puts back only the release it had moved, and deletes nothing behind a link at the end", async () => {
    const moved = pair({ cut: whileMoved });
    await moved.computer.again().catch(() => {});
    moved.heal();
    // Both come before it by name.
    const copies = ["-.0a1b2c3d", "0-copy"].map((end) => `.aside.${moved.there.current}.${end}`);
    for (const copy of copies) mkdirSync(join(moved.there.installRoot, copy));
    expect((await moved.computer.again()).kind).toBe("dure.backend.remove.done");
    expect(root(moved.there)).toEqual(expect.arrayContaining([copies[1]]));

    const { there, computer, heal } = pair({ cut: inOwn("half") });
    await computer.again().catch(() => {});
    heal();
    rmSync(join(there.installRoot, "bin"), { recursive: true });
    there.file("mine/dure", "mine");
    symlinkSync(there.at("mine"), join(there.installRoot, "bin"));
    expect((await computer.again()).kind).toBe("dure.backend.remove.done");
    expect(readFileSync(there.at("mine/dure"), "utf8")).toBe("mine");
  });

  it("names what it can't delete at the end, and tries that again the next time", async () => {
    const { there, computer, heal } = pair({ cut: inOwn("half") });
    await computer.again().catch(() => {});
    heal();
    there.file("stand-ins/rm", '#!/bin/sh\ncase "$*" in *.gone.*) exit 1;; esac\nexec /bin/rm "$@"\n', 0o755);
    const error = await computer.again().catch((failure) => failure);
    expect(error.code).toBe("backend_remove_stopped");
    expect(error.message).toMatch(new RegExp(`these couldn't be deleted: \\.gone\\.${there.current.replace("+", "\\+")}\\.`));
    expect(computer.profiles()).toContain("build");
    expect((await computer.plan()).continues).toBe("files");
    rmSync(there.at("stand-ins/rm"));
    expect((await computer.again()).kind).toBe("dure.backend.remove.done");
    expect(root(there)).toBeNull();
  });

  it("deletes nothing where no removal has stopped the backend, however broken the install is", () => {
    const { there } = pair();
    mkdirSync(join(there.installRoot, `.gone.${RELEASE}.0a1b2c3d`));
    rmSync(join(there.installRoot, "current"));
    const before = tree(there.installRoot);
    expect(there.sh(HOST_LEFTOVERS_SCRIPT).status).not.toBe(0);
    expect(tree(there.installRoot)).toEqual(before);
  });

  it("does nothing while a release works there, or no removal has stopped the backend", () => {
    const { there } = pair();
    mkdirSync(join(there.installRoot, `.gone.${RELEASE}.0a1b2c3d`));
    const before = tree(there.installRoot);
    expect(there.sh(HOST_LEFTOVERS_SCRIPT).status).not.toBe(0);
    writeFileSync(there.at(".dure/backend/removal.json"), '{"schemaVersion":1,"generation":"x","descriptor":"","stopped":true}\n');
    expect(there.sh(HOST_LEFTOVERS_SCRIPT).status).not.toBe(0);
    expect(tree(there.installRoot)).toEqual(before);
  });

  it("makes the folder of the install's lock where a server has none", async () => {
    const { there, computer } = pair();
    expect(existsSync(there.at(".cache"))).toBe(false);
    expect((await computer.again()).kind).toBe("dure.backend.remove.done");
  });
});
