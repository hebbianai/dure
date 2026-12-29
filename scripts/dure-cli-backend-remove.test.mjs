import { spawnSync } from "node:child_process";
import {
  chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { HOST_RELEASES_SCRIPT, HOST_REMOVE_FACTS_SCRIPT, parseRemoveFacts } from "../cli/lib/backend-remove-host.mjs";
import { formatBackendRemovalPlan, planBackendRemoval } from "../cli/lib/backend-remove.mjs";
import { mutateOrchestrationIntegrations } from "../cli/lib/orchestration-integration.mjs";
import { hmuxSession } from "./lib/dure-session-test-fixture.mjs";
import { CAPABILITIES, computerOf, FACTS, GENERATION, LISTED, RELEASE, success } from "./lib/backend-remove-server.mjs";

const scratch = [];
afterEach(() => {
  for (const path of scratch.splice(0)) rmSync(path, { recursive: true, force: true });
});
function temporary(prefix) {
  const path = mkdtempSync(join(tmpdir(), prefix));
  scratch.push(path);
  return path;
}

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

const readHome = (home, environment = {}) =>
  spawnSync("/bin/sh", ["-s"], {
    input: HOST_REMOVE_FACTS_SCRIPT, env: { HOME: home, PATH: process.env.PATH, ...environment },
  });
const factsOf = (home, environment) => parseRemoveFacts(readHome(home, environment).stdout);

const computer = (server) => computerOf(temporary("dure-remove-computer-"), server);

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
      folders: [],
      skills: false,
      unread: [],
      app: null,
      cache: false,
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
      releases: [], commands: [], service: false, chatRuntime: null, data: null, settings: [], app: null,
    });
    mkdirSync(join(home, ".local/share/io.hebbian.ade"), { recursive: true });
    expect(factsOf(home).app).toBe("~/.local/share/io.hebbian.ade");
  });

  it("finds every file the real integration installer writes", () => {
    const { home } = serverHome();
    rmSync(join(home, ".claude.json"));
    const files = () => readdirSync(home, { recursive: true }).map(String)
      .filter((name) => statSync(join(home, name)).isFile());
    const before = new Map(files().map((name) => [name, readFileSync(join(home, name), "utf8")]));
    mutateOrchestrationIntegrations({
      action: "install", global: true, approval: true, homeDirectory: home, workspaceRoot: home,
      cliScriptPath: fileURLToPath(new URL("../cli/dure.mjs", import.meta.url)),
      channel: "stable", transportRef: "direct-outbound",
    });
    const written = files().filter((name) =>
      readFileSync(join(home, name), "utf8") !== before.get(name) && !name.startsWith(".dure/"));

    const { settings, folders, settingsCopies, unread } = factsOf(home);

    expect(unread).toEqual([]);
    expect(written).toEqual(expect.arrayContaining([
      ".claude.json", ".claude/settings.json", ".codex/config.toml", ".codex/hooks.json",
    ]));
    expect(settingsCopies).toEqual([expect.stringMatching(/^~\/\.codex\/config\.toml\.before-dure-\d{4}-\d\d-\d\d$/)]);
    const named = [...settings, ...folders, ...settingsCopies].map((name) => name.slice(2));
    expect(written.filter((name) => !named.some((path) => name === path || name.startsWith(`${path}/`)))).toEqual([]);
  });

  it.each([".dure", ".local/share/hebbian-ide-cli"])("keeps shared Gemini installations for a channel under %s", (root) => {
    const { home, file } = serverHome();
    const extension = ".gemini/extensions/dure-lifecycle-v2";
    file(`${extension}/gemini-extension.json`);
    file(`.dure/accounts/gemini-work/${extension}/gemini-extension.json`);
    file(`${root}/channels/dev/keep`);
    expect(factsOf(home).folders).toEqual([]);
  });

  it("finds every folder a provider's launch adds to its home, in the home and in an account's", async () => {
    const { home } = serverHome();
    const account = join(home, ".dure/accounts/antigravity-work");
    const controlFolders = [];
    const controls = [join(home, ".dure"), join(home, ".dure/managed-backend-hooks")];
    for (const control of controls) {
      mkdirSync(control, { recursive: true, mode: 0o700 });
      chmodSync(control, 0o700);
    }
    const installers = {
      "managed-antigravity-plugin.mjs": ({ prepareAntigravityPlugin }, control) => {
        prepareAntigravityPlugin(control, { HOME: home });
        prepareAntigravityPlugin(control, { HOME: home }, join(account, ".gemini"));
      },
      "managed-cursor-plugin.mjs": ({ prepareCursorPlugin }) => {
        for (const control of controls) {
          const plugin = prepareCursorPlugin(control, { HOME: home });
          expect(prepareCursorPlugin(control, { HOME: account })).toBe(plugin);
          controlFolders.push(`~${dirname(plugin).slice(home.length)}`);
        }
        expect(existsSync(join(home, ".cursor"))).toBe(false);
        expect(existsSync(join(account, ".cursor"))).toBe(false);
      },
      "managed-gemini-extension.mjs": ({ prepareGeminiExtension, prepareGeminiExtensionSource }, control) => {
        prepareGeminiExtension(control, { HOME: home });
        for (const directory of controls) {
          const source = prepareGeminiExtensionSource(directory);
          controlFolders.push(`~${dirname(source).slice(home.length)}`);
        }
        const installed = join(home, ".gemini/extensions/dure-lifecycle-v2");
        cpSync(prepareGeminiExtensionSource(control), installed, { recursive: true });
        writeFileSync(join(installed, ".gemini-extension-install.json"), "{}");
      },
      "managed-qwen-extension.mjs": ({ prepareQwenExtension }, control) =>
        prepareQwenExtension(control, { HOME: home }),
    };
    // Every shipped installer runs here, and its actual folder is in the plan.
    const resources = new URL("../crates/dure-app/resources/", import.meta.url);
    const shipped = readdirSync(resources).filter((name) =>
      name !== "managed-hook-extension.mjs" &&
      readFileSync(new URL(name, resources), "utf8").includes("prepareHookExtension"));
    expect(shipped.sort()).toEqual(Object.keys(installers));
    mkdirSync(account, { mode: 0o700 });
    const control = temporary("dure-remove-control-");
    for (const name of shipped) installers[name](await import(new URL(name, resources).href), control);

    const written = [...controlFolders, ...[home, account].flatMap((base) => [
      ".gemini/config/plugins", ".gemini/extensions", ".qwen/extensions",
    ].flatMap((parent) => (existsSync(join(base, parent)) ? readdirSync(join(base, parent)) : [])
      .map((name) => `~${join(base, parent, name).slice(home.length)}`)))];

    expect(written.length).toBeGreaterThanOrEqual(4);
    expect(factsOf(home).folders.sort()).toEqual(written.sort());
  });

  it("finds an account's copied hooks and the hook an older CLI added", () => {
    const { home, file } = serverHome();
    file(".dure/accounts/work/hooks.json", `{"command":"${home}/.codex/dure/orchestration/hook.mjs"}`);
    file(".claude/settings.json", '{"command":"dure checkpoint --hook-json"}');
    file(".gemini/settings.json", '{"command":"dure checkpoint --hook-json"}');
    expect(factsOf(home).settings).toEqual(expect.arrayContaining([
      "~/.claude/settings.json", "~/.gemini/settings.json", "~/.dure/accounts/work/hooks.json",
    ]));
  });

  it("finds the skills, the cache, and a linked release folder it won't read through", () => {
    const { home, file } = serverHome();
    file(".dure/skills/receipts/claude/dure.json", "{}");
    file(".cache/dure-backend-install.lock");
    expect(factsOf(home)).toMatchObject({ skills: true, cache: true, unread: [] });
    const versions = join(home, ".local/share/hebbian-ide-cli/versions");
    const elsewhere = temporary("dure-remove-versions-");
    rmSync(versions, { recursive: true });
    symlinkSync(elsewhere, versions);
    expect(factsOf(home)).toMatchObject({ releases: [], unread: ["~/.local/share/hebbian-ide-cli"] });
  });

  // A file's mode stops nobody who runs as root.
  it.skipIf(process.getuid?.() === 0).each([
    ["a settings file", ".claude.json", "~/.claude.json"],
    ["an account's settings file", ".dure/accounts/work/.claude.json", "~/.dure/accounts/work/.claude.json"],
    ["the accounts", ".dure/accounts", "~/.dure/accounts"],
    ["the releases", ".local/share/hebbian-ide-cli/versions", "~/.local/share/hebbian-ide-cli"],
    ["a folder above the releases", ".local/share", "~/.local/share"],
    ["a provider's home", ".codex", "~/.codex/config.toml"],
    ["a provider's home with only Dure's folder in it", ".gemini", "~/.gemini/config/plugins"],
    ["a release", `.local/share/hebbian-ide-cli/versions/${RELEASE}`,
      `~/.local/share/hebbian-ide-cli/versions/${RELEASE}`],
    ["a release's program", `.local/share/hebbian-ide-cli/versions/${RELEASE}/bin`,
      `~/.local/share/hebbian-ide-cli/versions/${RELEASE}`],
    ["the chat runtime", ".dure/runtimes", "~/.dure/runtimes"],
    ["the skills", ".dure/skills", "~/.dure/skills/receipts"],
  ])("says that %s can't be read", (_what, path, unread) => {
    const { home } = serverHome();
    mkdirSync(join(home, ".gemini"));
    mkdirSync(join(home, ".dure/skills"));
    chmodSync(join(home, path), 0);
    try {
      expect(factsOf(home).unread).toContain(unread);
    } finally {
      chmodSync(join(home, path), 0o700);
    }
  });

  it.skipIf(process.getuid?.() === 0)("says that the app's folder can't be looked for", () => {
    const { home } = serverHome();
    const data = temporary("dure-remove-data-");
    chmodSync(data, 0);
    try {
      expect(factsOf(home, { XDG_DATA_HOME: data }).unread).toEqual(["$XDG_DATA_HOME"]);
    } finally {
      chmodSync(data, 0o700);
    }
  });

  it("reads an account whatever its name, and passes over a file beside the accounts", () => {
    const { home, file } = serverHome();
    file(".dure/accounts/index.json", "{}");
    for (const name of ["claude-개인", "my work"]) {
      file(`.dure/accounts/${name}/.claude.json`, '{"mcpServers":{"dure-orchestration":{}}}');
    }
    const facts = factsOf(home);
    expect(facts.unread).toEqual([]);
    expect(facts.settings).toEqual(expect.arrayContaining([
      "~/.dure/accounts/claude-개인/.claude.json", "~/.dure/accounts/my work/.claude.json",
    ]));
    file(".dure/accounts/a\nb/.claude.json", "{}");
    expect(factsOf(home).unread).toEqual(["an account in ~/.dure/accounts with a line break in its name"]);
  });

  it("knows the install's own commands and settings in a home behind a link", () => {
    const { home, file } = serverHome();
    const linked = join(temporary("dure-remove-link-"), "home");
    symlinkSync(home, linked);
    const real = realpathSync(join(home, ".local/share/hebbian-ide-cli"));
    rmSync(join(home, ".local/bin/dure"));
    symlinkSync(join(real, "launcher/dure.mjs"), join(home, ".local/bin/dure"));
    file(".claude.json", `{"command":"${real}/current/bin/node"}`);
    const facts = factsOf(linked);
    expect(facts.commands).toEqual(["dure"]);
    expect(facts.otherCommands).toEqual(["hebbian-ide"]);
    expect(facts.settings).toContain("~/.claude.json");
  });

  it("finds the app's folder in both places it can be", () => {
    const { home } = serverHome();
    const data = temporary("dure-remove-data-");
    expect(factsOf(home, { XDG_DATA_HOME: data }).app).toBeNull();
    mkdirSync(join(data, "io.hebbian.ade"));
    expect(factsOf(home, { XDG_DATA_HOME: data }).app).toBe(join(data, "io.hebbian.ade"));
    mkdirSync(join(home, ".local/share/io.hebbian.ade"));
    expect(factsOf(home, { XDG_DATA_HOME: temporary("dure-remove-data-") }).app).toBe("~/.local/share/io.hebbian.ade");
  });

  it("measures a ~/.dure that is a link to another disk", () => {
    const { home } = serverHome();
    const disk = temporary("dure-remove-disk-");
    writeFileSync(join(disk, "store"), Buffer.alloc(3 * 1024 * 1024, 1));
    rmSync(join(home, ".dure"), { recursive: true });
    symlinkSync(disk, join(home, ".dure"));
    expect(factsOf(home).data.bytes).toBeGreaterThanOrEqual(3 * 1024 * 1024);
  });

  it("lets no name on the server pass for a line of its own", () => {
    const { home } = serverHome();
    const versions = join(home, ".local/share/hebbian-ide-cli/versions");
    mkdirSync(join(versions, "x\napp=present"));
    // Some shells' echo makes a line break of these two characters.
    const escaped = "x\\napp=present";
    mkdirSync(join(versions, escaped));
    mkdirSync(join(home, `.dure/accounts/${escaped}/.claude.json`), { recursive: true });
    const facts = factsOf(home);
    expect(facts.app).toBeNull();
    expect(facts.unknownReleases.sort()).toEqual(["notes", "unnamed", escaped].sort());
    expect(facts.unread).toEqual([`~/.dure/accounts/${escaped}/.claude.json`]);
  });

  it("takes an answer that was cut short for none", () => {
    const whole = readHome(serverHome().home).stdout.toString("utf8");
    expect(parseRemoveFacts(Buffer.from(whole.slice(0, -10)))).toBeNull();
  });
});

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
    expect(text).toContain("This only shows the plan: nothing was changed.");
    expect(text).toContain(
      "/home/dure/.dure (1 MB): sign-ins and history, with Slack and phone credentials and the key phones trust this " +
        "server by. Delete it yourself before you give the server to someone else",
    );
    expect(text).toContain("1 paired phone: Pixel");
    expect(text).toContain("backend profiles build, build-2");
  });

  it.each([
    ["a Mac", { facts: FACTS.replace("system=Linux", "system=Darwin") }, "backend_remove_host_unsupported"],
    ["the app used there", { facts: FACTS.replace("read=all", "app=~/.local/share/io.hebbian.ade\nread=all") }, "backend_remove_app_installed"],
    ["settings it couldn't read", { facts: FACTS.replace("read=all", "unread=~/.codex/hooks.json\nread=all") },
      "backend_remove_unknown"],
    ["releases it couldn't read",
      { facts: "system=Linux\nhome=/home/dure\nunread=~/.local/share/hebbian-ide-cli\nread=all\n" },
      "backend_remove_unknown"],
    ["nothing there any more",
      { facts: "system=Linux\nhome=/home/dure\nread=all\n", answers: { "backend.ping": { refused: "backend_gone" } } },
      "backend_remove_nothing_there"],
    ["only a release left that a terminal runs on",
      { facts: `system=Linux\nhome=/home/dure\nrelease=271360 ${RELEASE}\nread=all\n`, answers: { "backend.ping": { refused: "backend_gone" } } },
      "backend_remove_nothing_there"],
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
    const why = code === "backend_remove_nothing_there" ? "Nothing to stop or remove" : "It can't be removed now";
    expect(formatBackendRemovalPlan(report)).toContain(`${why}: ${report.refusal.message}.`);
  });

  it("says only what stays, and the one command left to run, once nothing is there any more", async () => {
    const report = await computer({
      facts: "system=Linux\nhome=/home/dure\ndataKiB=2048\nskills=present\nread=all\n",
      answers: { "backend.ping": { refused: "backend_gone" } },
    }).plan();
    const text = formatBackendRemovalPlan(report);
    expect(text).toContain("dure profiles remove build forgets it on this computer");
    expect(text).toContain("/home/dure/.dure (2 MB): sign-ins and history");
    expect(text).toContain("Delete the folders there whose names start with dure yourself");
    expect(text).not.toMatch(/What stops|Removed from|Left there|unknown|too old|uninstall first|<ID>/);
  });

  it("keeps naming what is left of Dure after its backend went", async () => {
    const report = await computer({
      facts: `system=Linux\nhome=/home/dure\nrelease=271360 ${RELEASE}\nchatRuntimeKiB=2048\nsettings=~/.claude.json\naside=1024 0.2.143+aa.123\nread=all\n`,
      answers: { "backend.ping": { refused: "backend_gone" } },
    }).plan();
    const text = formatBackendRemovalPlan(report);
    expect(text).toContain("Left there of Dure, for you to delete:");
    expect(text).toContain(`Dure ${RELEASE} (265 MB), once nothing there uses it, which can't be told now`);
    expect(text).toContain("what an earlier cleanup left of Dure 0.2.143+aa.123 (1 MB), once nothing there uses it");
    expect(text).toContain("the Claude chat runtime (2 MB)");
    expect(text).toContain("Dure's own entries in ~/.claude.json");
  });

  it("says how to stop an agent on that backend", async () => {
    const sessions = [hmuxSession(1, { provider_id: "claude", health: "healthy" })];
    const report = await computer({ answers: { "sessions.list": { schemaVersion: 1, complete: true, sessions } } }).plan();
    expect(report.refusal.message).toContain("dure stop <AGENT> --keep --backend build");
  });

  const listing = (more) =>
    `releases=${JSON.stringify({ kind: "dure.releases", releases: [], unrecognized: [], leftovers: [], ...more })}`;
  const used = (id, uses, changed = false) =>
    ({ id, bytes: 2 ** 20, changed, uses: Object.entries(uses).map(([use, by]) => ({ use, by })) });

  it("takes the releases from the one in use there, and names what keeps one", async () => {
    const report = await computer({
      releases: listing({
        releases: [
          used("0.2.5+a", { current: ["current"], command: ["/home/dure/.local/bin/dure"], process: [41, 42] }),
          used("0.2.4+b", { provider_settings: ["/home/dure/.claude.json"] }),
          used("0.2.3+c", { project_settings: ["/home/dure/work/shop/.mcp.json"], process: [43] }),
          used("0.2.2+d", { session: ["0.2.2+c0ffee000000"] }),
          used("0.2.1+e", {}, true),
          used("0.2.0+f", { command: ["/home/dure/.local/bin/dure", "/home/dure/.local/bin/my-hmux"] }),
        ],
        unrecognized: ["notes"],
        leftovers: [{ id: "0.1.9+a", bytes: 3 * 2 ** 20, uses: [] }, used("0.1.8+a", { session: ["0.1.8+c0ffee000000"] })],
      }),
    }).plan();

    expect(report.removes).toMatchObject({
      releases: [{ name: "0.2.5+a", bytes: 2 ** 20, processes: 2 }, { name: "0.2.4+b", processes: 0 }],
      leftovers: [{ name: "0.1.9+a", bytes: 3 * 2 ** 20 }],
    });
    expect(report.keeps.releases.map(({ name }) => name)).toEqual(["0.2.3+c", "0.2.2+d", "0.2.1+e", "0.2.0+f", "0.1.8+a"]);
    expect(report.keeps.unknownReleases).toEqual(["notes"]);
    const [goes, stays] = formatBackendRemovalPlan(report).split("Stays on the server:");
    expect(goes).toContain("a release that a program there still runs from by then stays");
    expect(goes).toContain("what an earlier cleanup left of Dure 0.1.9+a (3 MB)");
    expect(stays).toContain("Dure 0.2.3+c (1 MB): a project's settings name it (/home/dure/work/shop/.mcp.json)");
    expect(stays).toContain("Dure 0.2.2+d (1 MB): a terminal there runs on it");
    expect(stays).toContain("Dure 0.2.1+e (1 MB): its files changed since Dure installed it");
    expect(stays).toContain("Dure 0.2.0+f (1 MB): your own link leads to it (/home/dure/.local/bin/my-hmux)");
  });

  it.each([
    ["can't tell what uses a release", `releases=${JSON.stringify({ error: { message: "Dure cannot tell which releases are in use" } })}`,
      "Dure cannot tell which releases are in use"],
    ["answers something else", "releases=hello\n", "the installed releases"],
    ["takes too long", { kind: "timeout" }, "the installed releases"],
  ])("refuses when the release there %s", async (_what, releases, said) => {
    const report = await computer({ releases }).plan();
    expect(report.refusal.code).toBe("backend_remove_unknown");
    expect(report.refusal.message).toContain(said);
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
      "2 agents: claude session session-1 in /repo/worktree, codex session session-4 in /repo/worktree",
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

  it("doesn't say that a backend which answers isn't there", async () => {
    const report = await computer({ facts: "system=Linux\nhome=/home/dure\nread=all\n" }).plan();
    expect(report.refusal.code).toBe("backend_remove_not_installed");
  });

  it("doesn't say that a backend which no longer does what was pinned is silent", async () => {
    const report = await computer({ pinned: [...CAPABILITIES, "gone.v1"] }).plan();
    expect(report.backend).toBe("replaced");
    expect(report.refusal.code).toBe("backend_remove_other_backend");
  });

  it("says which of the app's folders is there, and that lingering, the cache and a settings copy are", async () => {
    const facts = FACTS.replace("read=all", "app=~/.local/share/io.hebbian.ade\ncache=present\nLinger=yes\n" +
      "settingsCopy=~/.codex/config.toml.before-dure-2026-12-19\nread=all");
    const report = await computer({ facts }).plan();
    expect(report.refusal.message).toContain("(~/.local/share/io.hebbian.ade)");
    expect(report).toMatchObject({ removes: { cache: true }, keeps: { lingering: true } });
    const text = formatBackendRemovalPlan(report);
    expect(text).toContain("Dure's own files in ~/.cache");
    expect(text).toContain("loginctl disable-linger turns it off");
    expect(text).toContain("your settings as they were before Dure changed them: ~/.codex/config.toml.before-dure-2026-12-19");
  });

  it("names what it couldn't read", async () => {
    const facts = FACTS.replace("read=all", "unread=~/.codex/hooks.json\nread=all");
    expect((await computer({ facts }).plan()).refusal.message).toContain("(~/.codex/hooks.json)");
  });

  it("asks for what the backend does now, not only for what it did when it was pinned", async () => {
    const report = await computer({
      pinned: CAPABILITIES.filter((capability) => capability !== "phone_hub.v1"),
      answers: { "phone_hub.team_list": { schemaVersion: 1, organizations: [{ name: "Labs" }] } },
    }).plan();
    expect(report.stops.teams).toEqual(["Labs"]);
    expect(report.refusal.code).toBe("backend_remove_team_hosted");
  });

  it("prints a name from the backend on its own line, without control characters", async () => {
    const label = "Pixel\u001b[2J\nIt can be removed now";
    const report = await computer({
      answers: {
        "phone_hub.devices": { schemaVersion: 1, devices: [{ label }] },
        "phone_hub.team_list": { schemaVersion: 1, organizations: [{ name: label }] },
      },
    }).plan();
    const text = formatBackendRemovalPlan(report);
    expect(text).not.toContain("\u001b");
    expect(text.split("\n")).not.toContain("It can be removed now");
    expect(text).toContain("1 paired phone: Pixel [2J It can be removed now");
  });

  it("says when an agent may have ended already", async () => {
    const report = await computer({
      answers: {
        "sessions.list": {
          schemaVersion: 1, complete: true,
          sessions: [hmuxSession(1, { provider_id: "claude", health: "stale_transport" })],
        },
      },
    }).plan();
    expect(report.refusal.code).toBe("backend_remove_agents_running");
    expect(formatBackendRemovalPlan(report)).toMatch(/1 agent: claude session \S+ \(may have ended\)/);
  });

  it.each([
    ["took too long", { kind: "timeout" }],
    ["wrote too much", { kind: "output_limit" }],
    ["failed there", { kind: "nonzero", code: 1 }],
  ])("doesn't call a server unreachable whose script %s", async (_what, ssh) => {
    await expect(computer({ ssh }).plan()).rejects.toMatchObject({ code: "backend_remove_host_unreadable" });
  });

  it("distinguishes a refused login from an unreachable server", async () => {
    const ssh = { kind: "nonzero", code: 255, loginDenied: true };
    await expect(computer({ ssh }).plan()).rejects.toMatchObject({
      code: "backend_remove_ssh_failed",
      message: expect.stringMatching(/^(?!.*can't be reached).*Key file/),
    });
  });

  it("says only that it changed nothing on a server it can't reach, which may be off", async () => {
    await expect(computer({ ssh: { kind: "nonzero", code: 255 } }).plan()).rejects.toMatchObject({
      code: "backend_remove_ssh_failed",
      message: expect.stringMatching(/^(?!.*running).*nothing there was removed or changed/),
    });
  });

  describe("what it says beyond what stops and goes", () => {
    const agent = (index, overrides) => hmuxSession(index, { provider_id: "claude", health: "healthy", ...overrides });
    const inFolder = (index, path, overrides) =>
      agent(index, { ...overrides, workingDirectory: { ...agent(index).workingDirectory, path } });
    const NAMING = [...CAPABILITIES, "agent_runtime.native_session.resolve.v1", "agent_spawn.list"];
    const named = (runs, agents = ({ sessionId }) => [{ agentId: `agent-${sessionId}` }]) => ({
      "sessions.list": { schemaVersion: 1, complete: true, sessions: [agent(1), agent(2)] },
      "agent_runtime.native_session.resolve.v1": (body) =>
        ({ schemaVersion: 1, sessionId: body.sessionId, complete: true,
          agents: agents(body).map((owner) => ({ ...owner, workspaceId: body.workspaceId, bindingGeneration: 1 })) }),
      "agent_spawn.list": ({ selector }) => ({ schemaVersion: 1, runs: runs(selector), nextCursor: null }),
    });
    const names = (report) => report.stops.agents.map(({ name }) => name);

    it("names an agent as its Run does, and none that has no name of its own", async () => {
      const runs = (agentId) => [{ agentId, name: agentId === "agent-session-1" ? "fix-login" : "claude-7f3", agentNameSupplied: agentId === "agent-session-1" }];
      const report = await computer({ capabilities: NAMING, answers: named(runs) }).plan();
      expect(names(report)).toEqual(["fix-login", null]);
      expect(formatBackendRemovalPlan(report)).toContain("2 agents: fix-login (claude) in /repo/worktree, claude session session-2 in /repo/worktree");
    });

    it("names a Chat's agent as the listing does, and asks nothing more for it", async () => {
      const chat = {
        agentId: "agent-chat", name: "fix-login", interactionSessionId: "chat-1", timelineEpoch: "timeline-1",
        lifecycle: "running", activity: "waiting", attention: "none", turnCompletedSequence: "1",
        executionProfile: { kind: "provider_default" },
      };
      const { plan, asked } = computer({
        capabilities: NAMING,
        answers: { ...named(() => []), "sessions.list": { schemaVersion: 1, complete: true, sessions: [agent(1, { chatRuntime: chat })] } },
      });
      expect(names(await plan())).toEqual(["fix-login"]);
      expect(asked).not.toContain("agent_spawn.list");
    });

    it.each([
      ["no Run started it", named(() => [])],
      ["two agents are bound to its session", named((agentId) => [{ agentId, name: "x", agentNameSupplied: true }], () => [{ agentId: "a" }, { agentId: "b" }])],
      ["its name can't be read", { ...named(() => []), "agent_spawn.list": { refused: "store_failed" } }],
    ])("says no name when %s, and still plans", async (_why, answers) => {
      const report = await computer({ capabilities: NAMING, answers }).plan();
      expect(names(report)).toEqual([null, null]);
      expect(report.refusal.code).toBe("backend_remove_agents_running");
    });

    it("asks no backend for names that doesn't keep them", async () => {
      const { plan, asked } = computer({ answers: named(() => []) });
      expect(names(await plan())).toEqual([null, null]);
      expect(asked).not.toContain("agent_spawn.list");
    });

    it("looks through every worktree of the backend's projects and where agents work, measuring nothing", async () => {
      const asks = [];
      const { plan, asked } = computer({
        answers: {
          "sessions.list": { schemaVersion: 1, complete: true, sessions: [inFolder(1, "/home/dure/else/it's mine"), agent(2, { health: "exited" })] },
          "storage.inspect": (body) => {
            asks.push(body);
            return { schemaVersion: 1, repositories: [
              { projects: [{ displayName: "shop" }], storage: {
                checkouts: [{ path: "/home/dure/work/shop" }], unmeasured: [{ path: "/home/dure/work/shop/.worktrees/a" }] } },
              { projects: [{ displayName: "old" }, { displayName: "old docs" }], error: { code: "x", message: "y" } },
            ] };
          },
        },
        worktrees: "uncommitted=/home/dure/work/shop\nunread=/mnt/gone\nread=all\n",
      });
      const report = await plan();
      expect(asks).toEqual([{ schemaVersion: 1, timeLimitMs: 0 }]);
      const script = asked.find((entry) => entry.startsWith("# dure-backend-remove worktrees"));
      expect(script).toContain(`\nset -- '/home/dure/work/shop' '/home/dure/work/shop/.worktrees/a' '/home/dure/else/it'\\''s mine'\n`);
      expect(report.keeps.worktrees).toEqual({
        uncommitted: ["/home/dure/work/shop"], unread: ["/mnt/gone", "project old, old docs"],
      });
      expect(formatBackendRemovalPlan(report)).toContain(
        "Stays on the server:\n  uncommitted work in ~/work/shop\n" +
          "  worktrees that couldn't be checked for uncommitted work: /mnt/gone, project old, old docs\n",
      );
    });

    it("says that it couldn't look when the listing names no folders", async () => {
      const repositories = [{ projects: [{ displayName: "shop" }], storage: { checkouts: [{ path: 42 }] } }];
      const report = await computer({ answers: { "storage.inspect": { schemaVersion: 1, repositories } } }).plan();
      expect(report.keeps.worktrees).toBeNull();
      expect(report.refusal).toBeNull();
    });

    it.each([
      ["is too old to list them", { capabilities: CAPABILITIES.filter((name) => name !== "storage.time_limit.v1") }],
      ["is busy with another listing", { answers: { "storage.inspect": { refused: "storage_busy" } } }],
    ])("says that it couldn't look when the backend %s", async (_why, server) => {
      expect((await computer(server).plan()).keeps.worktrees).toBeNull();
    });

    it("names ten worktrees in words, and all of them in the report", async () => {
      const worktrees = `${Array.from({ length: 12 }, (_, index) => `uncommitted=/srv/w${index}`).join("\n")}\nread=all\n`;
      const report = await computer({ worktrees }).plan();
      expect(report.keeps.worktrees.uncommitted).toHaveLength(12);
      expect(formatBackendRemovalPlan(report)).toContain("/srv/w9 and 2 more, which --json lists");
    });

    it.each([
      ["ran out of time", { kind: "timeout" }],
      ["has no git", "git=absent\nread=all\n"],
      ["was cut short", "uncommitted=/srv/w\n"],
    ])("says that it couldn't look when the server %s, and still plans", async (_what, worktrees) => {
      const report = await computer({ worktrees }).plan();
      expect(report.keeps.worktrees).toBeNull();
      expect(report.refusal).toBeNull();
      expect(formatBackendRemovalPlan(report)).toContain("uncommitted work in your worktrees, if there is any: this couldn't look for it");
    });

    it.each([
      ["a release that can't say which releases are in use", { releases: "releases=absent\n" }],
      ["a phone hub that can't be turned off", { answers: { "phone_hub.status": { schemaVersion: 1, features: ["other.v1"] } } }],
      ["a phone hub that lists no features", { answers: { "phone_hub.status": { schemaVersion: 1 } } }],
    ])("asks for an update first with %s", async (_what, server) => {
      const report = await computer(server).plan();
      expect(report.refusal.code).toBe("backend_remove_update_first");
      expect(report.refusal.message).toContain("dure backend update");
    });

    it("can't say that the phones would hear of it when the hub doesn't answer", async () => {
      const report = await computer({ answers: { "phone_hub.status": { refused: "store_failed" } } }).plan();
      expect(report.stops.phones).toBeNull();
      expect(report.refusal.code).toBe("backend_remove_unknown");
    });

    it.each([
      ["~/.local/share/io.hebbian.ade", "/home/dure/.local/share/io.hebbian.ade"],
      ["/data/dure/io.hebbian.ade", "/data/dure/io.hebbian.ade"],
    ])("gives the app's folder %s as a field of its own", async (app, dataFolder) => {
      expect((await computer({ facts: FACTS.replace("read=all", `app=${app}\nread=all`) }).plan()).app).toEqual({ dataFolder });
      expect((await computer().plan()).app).toBeNull();
    });
  });

  it("refuses when the server's answer was cut short", async () => {
    await expect(computer({ facts: FACTS.replace("read=all\n", "") }).plan()).rejects.toMatchObject({
      code: "backend_remove_host_unreadable",
    });
  });
});
