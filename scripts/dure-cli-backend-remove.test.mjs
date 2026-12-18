import { spawnSync } from "node:child_process";
import {
  mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { HOST_REMOVE_FACTS_SCRIPT, parseRemoveFacts } from "../cli/lib/backend-remove-host.mjs";
import { formatBackendRemovalPlan, planBackendRemoval } from "../cli/lib/backend-remove.mjs";
import { hmuxSession } from "./lib/dure-session-test-fixture.mjs";
import { sshBackendProfile } from "./lib/dure-cli-ssh-fixture.mjs";

const scratch = [];
afterEach(() => {
  for (const path of scratch.splice(0)) rmSync(path, { recursive: true, force: true });
});
function temporary(prefix) {
  const path = mkdtempSync(join(tmpdir(), prefix));
  scratch.push(path);
  return path;
}

const RELEASE = "0.2.144+3d6680f524300276";
const GENERATION = `local-v1-${"a".repeat(32)}`;

/** Every path under `root` with what it holds and when it last changed. */
function contents(root) {
  return readdirSync(root, { recursive: true }).map(String).sort().map((name) => {
    const stat = statSync(join(root, name), { throwIfNoEntry: false });
    return [name, stat?.isFile() ? readFileSync(join(root, name), "utf8") : null, stat?.mtimeMs];
  });
}

/** A home as an install leaves it, with a person's own things beside it. */
function serverHome() {
  const home = temporary("dure-remove-home-");
  const file = (path, text = "") => {
    mkdirSync(dirname(join(home, path)), { recursive: true });
    writeFileSync(join(home, path), text);
  };
  const root = ".local/share/hebbian-ide-cli";
  file(`${root}/versions/${RELEASE}/bin/dure.mjs`, "x".repeat(4096));
  file(`${root}/versions/notes/todo.txt`, "mine");
  file(`${root}/launcher/dure.mjs`);
  mkdirSync(join(home, ".local/bin"), { recursive: true });
  symlinkSync(join(home, root, "launcher/dure.mjs"), join(home, ".local/bin/dure"));
  symlinkSync("/usr/bin/true", join(home, ".local/bin/hebbian-ide"));
  file(".config/systemd/user/dure-backend.service", "[Unit]");
  file(".config/systemd/user/dure-backend.service.d/mine.conf", "[Service]");
  file(".dure/runtimes/claude-code/runtime.js", "x".repeat(8192));
  file(".dure/backend/application-state.sqlite3", "x".repeat(4096));
  file(".claude.json", JSON.stringify({ mcpServers: { "dure-orchestration": {} } }));
  file(".codex/config.toml", "model = \"gpt\"\n");
  file(".dure/accounts/work/.claude.json", `{"command":"${join(home, root)}/versions/${RELEASE}/bin/node"}`);
  return { home, file };
}

const readHome = (home) =>
  spawnSync("/bin/sh", ["-s"], {
    input: HOST_REMOVE_FACTS_SCRIPT, env: { HOME: home, PATH: process.env.PATH },
  });

describe("what dure backend remove reads on the server", () => {
  it("finds what the install put there, names what it doesn't know, and changes nothing", () => {
    const { home } = serverHome();
    const before = contents(home);

    const facts = parseRemoveFacts(readHome(home).stdout);

    expect(facts).toMatchObject({
      home,
      releases: [{ name: RELEASE }],
      unknownReleases: ["notes"],
      commands: ["dure"],
      otherCommands: ["hebbian-ide"],
      service: true,
      serviceDropIn: true,
      settings: ["~/.claude.json", "~/.dure/accounts/work/.claude.json"],
      unreadSettings: false,
      app: false,
    });
    expect(facts.releases[0].bytes).toBeGreaterThan(0);
    expect(facts.chatRuntime.bytes).toBeGreaterThan(0);
    expect(facts.data.bytes).toBeGreaterThan(0);
    expect(contents(home)).toEqual(before);
  });

  it("reads an account with nothing of Dure's, and one the app is used in", () => {
    const { home, file } = { ...serverHome(), home: temporary("dure-remove-empty-") };
    void file;
    expect(parseRemoveFacts(readHome(home).stdout)).toMatchObject({
      releases: [], commands: [], service: false, chatRuntime: null, data: null, settings: [], app: false,
    });
    mkdirSync(join(home, ".local/share/io.hebbian.ade"), { recursive: true });
    expect(parseRemoveFacts(readHome(home).stdout).app).toBe(true);
  });

  it("lets no name on the server pass for a line of its own", () => {
    const { home } = serverHome();
    mkdirSync(join(home, ".local/share/hebbian-ide-cli/versions/x\napp=present"));
    const facts = parseRemoveFacts(readHome(home).stdout);
    expect(facts.app).toBe(false);
    expect(facts.unknownReleases).toContain("unnamed");
  });

  it("takes an answer that was cut short for none", () => {
    const whole = readHome(serverHome().home).stdout.toString("utf8");
    expect(parseRemoveFacts(Buffer.from(whole.slice(0, -10)))).toBeNull();
  });
});

const FACTS = [
  "system=Linux", "home=/home/dure", `release=271360 ${RELEASE}`, "command=dure", "service=present",
  "chatRuntimeKiB=297984", "dataKiB=299008", "settings=~/.claude.json", "read=all", "",
].join("\n");

const success = (stdout) => ({ kind: "success", stdout: Buffer.from(stdout) });

/** A computer whose profiles `build` and `build-2` reach one server, and that
 * server: `facts` as its script answers, `answers` by operation. */
function computer({ facts = FACTS, answers = {}, reachable = true, generation = GENERATION } = {}) {
  const root = temporary("dure-remove-computer-");
  const knownHosts = join(root, "known_hosts");
  writeFileSync(knownHosts, "build.example.test ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIpinned\n", { mode: 0o600 });
  const profile = (id, overrides = {}) => sshBackendProfile({
    id, host: "build.example.test", backendId: "dure-local", generation: GENERATION,
    capabilities: ["backend.transport.ssh_gateway", "phone_hub.v1", "schedule.list", "sessions.list",
      "sessions.list.pagination_v1"], ...overrides,
  });
  const catalog = {
    schemaVersion: 1, kind: "dure.backend_profiles",
    profiles: [
      { ...profile("other", { host: "other.example.test" }), default: true }, profile("build"), profile("build-2"),
    ],
  };
  writeFileSync(join(root, "backend-profiles.json"), JSON.stringify(catalog), { mode: 0o600 });
  writeFileSync(join(root, "backend-ssh-references.json"), JSON.stringify({
    schemaVersion: 1, kind: "dure.backend_ssh_references",
    references: ["build", "build-2", "other"].map((id) => ({
      reference: `known-hosts-profile:${id}`, kind: "known_hosts_file", path: knownHosts,
    })),
  }), { mode: 0o600 });
  const asked = [];
  const sshExchange = async (argv, input) => {
    if (!reachable) return { kind: "exit", code: 255, stdout: Buffer.alloc(0), stderr: Buffer.from("no route to host") };
    if (argv.at(-1) === "/bin/sh -s") {
      expect(input.toString("utf8")).toBe(HOST_REMOVE_FACTS_SCRIPT);
      return success(facts);
    }
    const request = JSON.parse(input.toString("utf8"));
    asked.push(request.operation);
    const given = answers[request.operation];
    const answer = typeof given === "function" ? given(request.body) : {
      "backend.ping": { schemaVersion: 1, status: "ready" },
      "sessions.list": { schemaVersion: 1, complete: true, sessions: [] },
      "schedule.list": { schemaVersion: 1, complete: true, schedules: [] },
      "phone_hub.devices": { schemaVersion: 1, devices: [] },
      "phone_hub.team_list": { schemaVersion: 1, organizations: [] },
      ...answers,
    }[request.operation];
    const refused = answer?.refused;
    return success(JSON.stringify({
      schemaVersion: 1, apiVersion: "dure.backend-transport/v1", requestId: request.requestId,
      kind: refused ? "dure.backend.error" : "dure.backend.response",
      backend: {
        id: "dure-local", generation, protocol: { major: 1, minor: 0 }, observedAtMs: Date.now(),
        capabilities: profile("build").expected.capabilities,
      },
      ...(refused ? { error: { code: refused, message: "refused" } } : { result: answer }),
    }));
  };
  return {
    root, asked,
    plan: () => planBackendRemoval({ profileId: "build" }, { environment: { DURE_HOME: root }, sshExchange }),
  };
}

describe("the plan for removing a backend", () => {
  it("says what goes, stays and is removed here, for every profile of that server, and writes nothing", async () => {
    const { root, plan, asked } = computer({
      answers: { "phone_hub.devices": { schemaVersion: 1, devices: [{ deviceId: "d1", label: "Pixel" }] } },
    });
    const before = contents(root);

    const report = await plan();

    expect(report).toMatchObject({
      kind: "dure.backend.remove.plan", profileId: "build", backend: "answers", refusal: null,
      stops: { agents: [], schedules: [], phones: ["Pixel"], teams: [] },
      removes: {
        releases: [{ name: RELEASE, bytes: 271360 * 1024 }], chatRuntime: { bytes: 297984 * 1024 },
        commands: ["dure"], service: true, providerSettings: ["~/.claude.json"],
      },
      keeps: { data: { path: "/home/dure/.dure", bytes: 1024 * 1024 } },
      here: { profiles: ["build", "build-2"] },
    });
    expect(asked).not.toContain("backend.shutdown");
    expect(contents(root)).toEqual(before);
    const text = formatBackendRemovalPlan(report);
    expect(text).toContain("nothing was changed, and this release can't carry it out yet");
    expect(text).toContain("/home/dure/.dure (1 MB): sign-ins and history, with Slack and phone credentials.");
    expect(text).toContain("1 paired phone: Pixel");
    expect(text).toContain("backend profiles build, build-2");
  });

  it.each([
    ["a Mac", { facts: FACTS.replace("system=Linux", "system=Darwin") }, "backend_remove_host_unsupported"],
    ["the app used there", { facts: FACTS.replace("read=all", "app=present\nread=all") }, "backend_remove_app_installed"],
    ["nothing there any more", { facts: "system=Linux\nhome=/home/dure\nread=all\n" }, "backend_remove_nothing_there"],
    ["another backend", { generation: `local-v1-${"b".repeat(32)}` }, "backend_remove_other_backend"],
    ["a backend that fails to answer", { answers: { "backend.ping": { refused: "backend_recovering" } } },
      "backend_remove_backend_silent"],
    ["a team it hosts", { answers: { "phone_hub.team_list": { schemaVersion: 1, organizations: [{ name: "Labs" }] } } },
      "backend_remove_team_hosted"],
    ["teams it can't list", { answers: { "phone_hub.team_list": { refused: "team_store_failed" } } },
      "backend_remove_unknown"],
    ["schedules it can't list", { answers: { "schedule.list": { refused: "store_failed" } } }, "backend_remove_unknown"],
    ["agents it can't list", { answers: { "sessions.list": { refused: "store_failed" } } }, "backend_remove_unknown"],
  ])("refuses for %s", async (_what, server, code) => {
    const report = await computer(server).plan();
    expect(report.refusal?.code).toBe(code);
    expect(formatBackendRemovalPlan(report)).toContain(`It can't be removed now: ${report.refusal.message}.`);
  });

  it("names every agent running there, on any page, and no shell or ended session", async () => {
    const session = (index, provider, health) => hmuxSession(index, { provider_id: provider, health });
    const first = [session(1, "claude", "healthy"), session(2, "local-shell", "healthy"), session(3, "codex", "exited")];
    const server = computer({
      answers: {
        "sessions.list": ({ page }) => page
          ? { schemaVersion: 1, complete: true, sessions: [session(4, "codex", "healthy")] }
          : { schemaVersion: 1, complete: true, sessions: first, truncation: { items: true, omittedCount: 1 } },
      },
    });

    const report = await server.plan();

    expect(report.stops.agents.map(({ provider }) => provider)).toEqual(["claude", "codex"]);
    expect(report.refusal.code).toBe("backend_remove_agents_running");
    expect(formatBackendRemovalPlan(report)).toContain(
      "2 agents: claude in /repo/worktree, codex in /repo/worktree",
    );
  });

  it("refuses when an agent could be missing from the list", async () => {
    const whole = { schemaVersion: 1, complete: true, sessions: [], truncation: { items: true, omittedCount: 9 } };
    const report = await computer({
      answers: { "sessions.list": ({ page }) => (page ? { refused: "store_failed" } : whole) },
    }).plan();
    expect(report.stops.agents).toBeNull();
    expect(report.refusal.code).toBe("backend_remove_unknown");
  });

  it("takes a phone hub that was never set up for one without phones", async () => {
    const absent = { refused: "phone_hub_identity_absent" };
    const report = await computer({ answers: { "phone_hub.devices": absent } }).plan();
    expect(report.stops.phones).toEqual([]);
    expect(report.refusal).toBeNull();
  });

  it("says a server it can't reach keeps its backend and agents", async () => {
    await expect(computer({ reachable: false }).plan()).rejects.toMatchObject({
      code: "backend_remove_ssh_failed",
      message: expect.stringContaining("Its backend and agents keep running"),
    });
  });

  it("refuses when the server's answer was cut short", async () => {
    await expect(computer({ facts: FACTS.replace("read=all\n", "") }).plan()).rejects.toMatchObject({
      code: "backend_remove_host_unreadable",
    });
  });
});
