import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parse as parseToml, stringify as stringifyToml } from "smol-toml";
import { afterEach, describe, expect, it, vi } from "vitest";
import { mutateOrchestrationIntegrations } from "../cli/lib/orchestration-integration.mjs";

const CLI = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../cli/dure.mjs");
const INSTALLER = pathToFileURL(path.resolve(path.dirname(CLI), "lib/orchestration-integration.mjs")).href;
const NAME = "dure-orchestration";
const roots = [];

afterEach(() => {
  vi.restoreAllMocks();
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

const readJson = (file) => JSON.parse(fs.readFileSync(file, "utf8"));
const writeJson = (file, value) => fs.writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`, { mode: 0o600 });

/** Every file below `root` with its permissions and content. */
function tree(root) {
  return fs
    .readdirSync(root, { recursive: true, withFileTypes: true })
    .filter((entry) => !entry.isDirectory() && !entry.parentPath.includes(".overlay-locks"))
    .map((entry) => path.join(entry.parentPath, entry.name))
    .sort()
    .map((file) => {
      const stat = fs.lstatSync(file);
      return [file, stat.mode & 0o7777, stat.isSymbolicLink() ? fs.readlinkSync(file) : fs.readFileSync(file, "utf8")];
    });
}

/** The relay entry an installed release writes. */
function relay(provider, release, versions = "/opt/dure/versions") {
  const bin = `${versions}/${release}/bin`;
  return {
    type: "stdio",
    command: `${bin}/dure-control-plane`,
    args: [
      "mcp-stdio-relay", "--node", `${bin}/node`, "--worker", `${bin}/lib/orchestration-mcp-server.mjs`,
      "--catalogue", `${bin}/orchestration-mcp-catalogue.json`,
      "--receipt-json", JSON.stringify({ schemaVersion: 1, provider, version: release }),
    ],
  };
}

/** A home with the person's own settings, both integrations installed in it,
 * and one account for each provider. `sync` makes their copies as the app does
 * when it starts an agent: Claude's servers go into the account's own state
 * file, hooks are copied, and Codex's config is written again without its
 * comments, so Dure's block loses its marks. */
function home() {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "dure-integration-accounts-")));
  roots.push(root);
  const at = (...names) => path.join(root, ...names);
  const account = (name, file) => at(".dure", "accounts", name, file);
  for (const folder of [".claude", ".codex", ".dure/accounts/claude-work", ".dure/accounts/codex-work"]) {
    fs.mkdirSync(at(folder), { recursive: true });
  }
  writeJson(at(".claude.json"), { mcpServers: { mine: { command: "mine" } } });
  writeJson(at(".claude", "settings.json"), {
    theme: "dark",
    hooks: { SessionStart: [{ matcher: "", hooks: [{ type: "command", command: "my-hook" }] }, { matcher: "later", hooks: [] }] },
  });
  writeJson(at(".codex", "hooks.json"), {
    hooks: { SessionStart: [{ matcher: "startup", hooks: [{ type: "command", command: "my-hook" }] }] },
  });
  fs.writeFileSync(at(".codex", "config.toml"), 'model = "m" # mine\n\n[mcp_servers.mine]\ncommand = "mine"\n');
  const options = { cliScriptPath: CLI, channel: "test", homeDirectory: root, global: true, approval: true };
  return {
    root,
    at,
    options,
    claude: (file) => account("claude-work", file),
    codex: (file) => account("codex-work", file),
    install: () => mutateOrchestrationIntegrations({ ...options, action: "install" }),
    uninstall: (more) => mutateOrchestrationIntegrations({ ...options, action: "uninstall", ...more }),
    sync() {
      writeJson(account("claude-work", ".claude.json"), {
        oauthAccount: { emailAddress: "person@example.invalid" },
        mcpServers: readJson(at(".claude.json")).mcpServers,
      });
      fs.copyFileSync(at(".claude", "settings.json"), account("claude-work", "settings.json"));
      fs.copyFileSync(at(".codex", "hooks.json"), account("codex-work", "hooks.json"));
      const config = parseToml(fs.readFileSync(at(".codex", "config.toml"), "utf8"));
      config.hooks = { state: { "/hooks.json:session_start:0:0": { trusted_hash: "sha256:mine" } } };
      fs.writeFileSync(account("codex-work", "config.toml"), stringifyToml(config), { mode: 0o600 });
    },
  };
}

function installed() {
  const person = home();
  person.install();
  person.sync();
  return person;
}

const codexServers = (file) => parseToml(fs.readFileSync(file, "utf8")).mcp_servers;
const mine = [{ type: "command", command: "my-hook" }];

describe.skipIf(process.platform === "win32")("dure integration uninstall and each account's copy", () => {
  it("takes Dure's entries out of every copy and leaves the rest as it was", () => {
    const { at, claude, codex, sync, uninstall, install } = home();
    sync();
    const before = [claude(".claude.json"), claude("settings.json"), codex("hooks.json")].map(readJson);
    const configBefore = parseToml(fs.readFileSync(codex("config.toml"), "utf8"));
    install();
    sync();
    expect(readJson(claude(".claude.json")).mcpServers[NAME]).toBeDefined();
    expect(fs.readFileSync(codex("config.toml"), "utf8")).not.toContain("DURE ORCHESTRATION MCP");
    expect(codexServers(codex("config.toml"))[NAME]).toBeDefined();
    fs.chmodSync(claude("settings.json"), 0o644);
    fs.chmodSync(at(".codex", "config.toml"), 0o640);

    expect(uninstall().map(({ status }) => status)).toEqual(["removed", "removed"]);

    expect([claude(".claude.json"), claude("settings.json"), codex("hooks.json")].map(readJson)).toEqual(before);
    expect(parseToml(fs.readFileSync(codex("config.toml"), "utf8"))).toEqual(configBefore);
    expect(fs.statSync(claude("settings.json")).mode & 0o777).toBe(0o644);
    expect(fs.statSync(claude(".claude.json")).mode & 0o777).toBe(0o600);
    expect(fs.statSync(at(".codex", "config.toml")).mode & 0o777).toBe(0o640);
    expect(fs.readdirSync(path.dirname(codex("x"))).sort()).toEqual(["config.toml", "hooks.json"]);
  });

  it("finds the entry of an older release, and of a hook that named another Node", () => {
    const { claude, codex, uninstall, at } = installed();
    const state = readJson(claude(".claude.json"));
    state.mcpServers[NAME] = relay("claude", "0.2.60+old");
    writeJson(claude(".claude.json"), state);
    const { type, ...server } = relay("codex", "0.2.88+old");
    const config = parseToml(fs.readFileSync(codex("config.toml"), "utf8"));
    config.mcp_servers[NAME] = server;
    fs.writeFileSync(codex("config.toml"), stringifyToml(config));
    const hooks = readJson(codex("hooks.json"));
    const script = at(".codex", "dure", "orchestration", "orchestration-lifecycle.mjs");
    hooks.hooks.SessionStart[1].hooks[0].command = `'/old/node' '${script}' --event session_start`;
    writeJson(codex("hooks.json"), hooks);

    uninstall();

    expect(readJson(claude(".claude.json")).mcpServers).toEqual({ mine: { command: "mine" } });
    expect(codexServers(codex("config.toml"))).toEqual({ mine: { command: "mine" } });
    expect(readJson(codex("hooks.json")).hooks.SessionStart).toEqual([{ matcher: "startup", hooks: mine }]);
  });

  it("leaves another server by the same name, in a copy and in the home", () => {
    const { at, claude, codex, uninstall } = installed();
    const other = { type: "stdio", command: "other", args: ["serve"] };
    const state = readJson(claude(".claude.json"));
    state.mcpServers[NAME] = other;
    writeJson(claude(".claude.json"), state);
    const config = `[mcp_servers.${NAME}]\ncommand = "other"\nargs = ["serve"]\n\n[mcp_servers.${NAME}.tools.ask]\napproval_mode = "approve"\n`;
    fs.writeFileSync(codex("config.toml"), config);
    uninstall();
    expect(readJson(claude(".claude.json")).mcpServers[NAME]).toEqual(other);
    expect(fs.readFileSync(codex("config.toml"), "utf8")).toBe(config);
    expect(fs.existsSync(at(".claude", "dure", "orchestration"))).toBe(false);
  });

  it("takes out the entry another installation of Dure wrote, as a home has one integration", () => {
    const { at, claude, uninstall } = installed();
    for (const file of [at(".claude.json"), claude(".claude.json")]) {
      const state = readJson(file);
      state.mcpServers[NAME] = relay("claude", "0.3.0", "/elsewhere/versions");
      writeJson(file, state);
    }
    uninstall();
    for (const file of [at(".claude.json"), claude(".claude.json")]) {
      expect(readJson(file).mcpServers).toEqual({ mine: { command: "mine" } });
    }
  });

  it("takes what was allowed for the server's tools with it, which Codex can't start without", () => {
    const { at, codex, uninstall } = installed();
    const allowed = `\n# about mine\n[mcp_servers.${NAME}.tools.ask]\napproval_mode = "approve"\n\n# stays\n[mcp_servers.mine.tools.ask]\napproval_mode = "approve"\n`;
    fs.appendFileSync(at(".codex", "config.toml"), allowed);
    fs.appendFileSync(codex("config.toml"), allowed);
    uninstall();
    for (const file of [at(".codex", "config.toml"), codex("config.toml")]) {
      expect(codexServers(file)).toEqual({ mine: { command: "mine", tools: { ask: { approval_mode: "approve" } } } });
      expect(fs.readFileSync(file, "utf8")).toContain("# stays\n[mcp_servers.mine.tools.ask]");
    }
    expect(fs.readFileSync(at(".codex", "config.toml"), "utf8")).toContain('model = "m" # mine\n');
  });

  it.each([
    ["isn't valid JSON", "claude", ".claude.json", (text) => `${text}token-secret`, /is not valid JSON/],
    ["isn't valid TOML", "codex", "config.toml", (text) => `${text}token = "secret\n`, /line \d+ is not valid TOML/],
    ["isn't text", "codex", "hooks.json", (text) => Buffer.concat([Buffer.from(text), Buffer.from([0xff])]), /not UTF-8 text/],
  ])("removes nothing at all when a copy %s", (_what, provider, name, damage, reason) => {
    const person = installed();
    const file = person[provider](name);
    fs.writeFileSync(file, damage(fs.readFileSync(file, "utf8")));
    const before = tree(person.root);
    let message;
    try {
      person.uninstall();
    } catch (error) {
      message = error.message;
    }
    expect(message).toMatch(/^nothing was removed: /);
    expect(message).toContain(file);
    expect(message).toMatch(reason);
    expect(message).not.toContain("secret");
    expect(tree(person.root)).toEqual(before);
  });

  it("removes nothing when the home's own settings can't be read, for either provider", () => {
    const person = installed();
    fs.appendFileSync(person.at(".codex", "hooks.json"), "token-secret");
    const before = tree(person.root);
    expect(() => person.uninstall()).toThrow(/^nothing was removed: .*\.codex\/hooks\.json \(it is not valid JSON\)/);
    expect(tree(person.root)).toEqual(before);
  });

  it("pays no attention to a broken file that doesn't name the integration", () => {
    const { claude, codex, uninstall } = installed();
    fs.writeFileSync(claude("settings.json"), "{ broken");
    uninstall();
    expect(fs.readFileSync(claude("settings.json"), "utf8")).toBe("{ broken");
    expect(codexServers(codex("config.toml"))).toEqual({ mine: { command: "mine" } });
  });

  it.each(["the person's own settings", "an account's copy"])("says what to do when %s are a link, and either way out works", (which) => {
    for (const wayOut of ["edit the file", "replace the link"]) {
      const person = installed();
      const file = which === "an account's copy" ? person.claude("settings.json") : person.at(".claude", "settings.json");
      const dotfile = person.at("dotfiles", "claude-settings.json");
      fs.mkdirSync(path.dirname(dotfile));
      fs.renameSync(file, dotfile);
      fs.symlinkSync(path.relative(path.dirname(file), dotfile), file);
      const before = tree(person.root);

      expect(() => person.uninstall()).toThrow(
        `nothing was removed: Dure's integration can't be taken out of ${file} (it is a link to ${dotfile}. ` +
          "Take Dure's entries out of that file yourself, or replace the link with the file). Run the command again once it can",
      );
      expect(tree(person.root)).toEqual(before);

      if (wayOut === "edit the file") {
        const settings = readJson(dotfile);
        const isDures = ({ command }) => command.includes("orchestration-lifecycle");
        for (const group of settings.hooks.SessionStart) group.hooks = group.hooks.filter((hook) => !isDures(hook));
        writeJson(dotfile, settings);
      } else {
        fs.rmSync(file);
        fs.renameSync(dotfile, file);
      }
      expect(person.uninstall().map(({ status }) => status)).toEqual(["removed", "removed"]);
      expect(fs.readFileSync(file, "utf8")).not.toContain("orchestration-lifecycle");
      expect(fs.readFileSync(file, "utf8")).toContain("my-hook");
      expect(fs.lstatSync(file).isSymbolicLink()).toBe(wayOut === "edit the file");
    }
  });

  it("refuses a copy that is a link, and never enters an account folder that is one", () => {
    const person = installed();
    const elsewhere = person.at("elsewhere");
    fs.mkdirSync(elsewhere);
    fs.copyFileSync(person.claude("settings.json"), path.join(elsewhere, "settings.json"));
    fs.symlinkSync(elsewhere, person.at(".dure", "accounts", "claude-linked"));
    const linked = fs.readFileSync(path.join(elsewhere, "settings.json"), "utf8");
    fs.renameSync(person.claude("settings.json"), person.at("real.json"));
    fs.symlinkSync(person.at("real.json"), person.claude("settings.json"));
    const before = tree(person.root);
    expect(() => person.uninstall()).toThrow(/nothing was removed: .*settings\.json \(it is a link to /);
    expect(tree(person.root)).toEqual(before);

    fs.unlinkSync(person.claude("settings.json"));
    person.uninstall();
    expect(fs.readFileSync(path.join(elsewhere, "settings.json"), "utf8")).toBe(linked);
  });

  it.skipIf(process.getuid?.() === 0)("removes nothing when an account folder can't be written", () => {
    const person = installed();
    const folder = path.dirname(person.codex("x"));
    const before = tree(person.root);
    fs.chmodSync(folder, 0o500);
    try {
      expect(() => person.uninstall()).toThrow(/nothing was removed: .*codex-work/);
      expect(tree(person.root)).toEqual(before);
    } finally {
      fs.chmodSync(folder, 0o700);
    }
  });

  it("repairs a Codex config that an earlier uninstall left with a tool's setting and no server", () => {
    const { at, codex, uninstall } = installed();
    uninstall();
    const left = `\n[mcp_servers.${NAME}.tools.ask]\napproval_mode = "approve"\n`;
    for (const file of [at(".codex", "config.toml"), codex("config.toml")]) fs.appendFileSync(file, left);
    uninstall();
    for (const file of [at(".codex", "config.toml"), codex("config.toml")]) {
      expect(codexServers(file)).toEqual({ mine: { command: "mine" } });
    }
  });

  it("leaves a tool's setting whose server a person wrote as keys", () => {
    const { at, uninstall } = installed();
    uninstall();
    const own = `[mcp_servers]\n${NAME}.command = "other"\n\n[mcp_servers.${NAME}.tools.ask]\napproval_mode = "approve"\n`;
    fs.writeFileSync(at(".codex", "config.toml"), own);
    uninstall();
    expect(fs.readFileSync(at(".codex", "config.toml"), "utf8")).toBe(own);
  });

  it("takes out entries that came back into the home after the uninstall", () => {
    const { at, uninstall } = installed();
    const files = [at(".claude.json"), at(".claude", "settings.json"), at(".codex", "config.toml"), at(".codex", "hooks.json")];
    const before = files.map((file) => fs.readFileSync(file));
    uninstall();
    const clean = files.map((file) => fs.readFileSync(file, "utf8"));
    files.forEach((file, index) => fs.writeFileSync(file, before[index]));
    uninstall();
    expect(files.map((file) => fs.readFileSync(file, "utf8"))).toEqual(clean);
  });

  it("finishes an uninstall by an earlier Dure that was killed once the payload was set aside", () => {
    const person = installed();
    const payloads = person.at(".claude", "dure");
    const aside = "orchestration.remove-1-00000000-0000-4000-8000-000000000000";
    fs.renameSync(path.join(payloads, "orchestration"), path.join(payloads, aside));
    fs.mkdirSync(path.join(payloads, "orchestration.remove-mine"));
    person.uninstall();
    expect(readJson(person.at(".claude.json"))).toEqual({ mcpServers: { mine: { command: "mine" } } });
    expect(fs.existsSync(person.at(".claude", "skills", NAME))).toBe(false);
    expect(fs.readdirSync(payloads)).toEqual(["orchestration.remove-mine"]);
  });

  it("keeps a file a person put beside the skill, and makes no file that wasn't there", () => {
    const { at, uninstall } = installed();
    fs.writeFileSync(at(".claude", "skills", NAME, "notes.md"), "mine");
    fs.unlinkSync(at(".codex", "hooks.json"));
    uninstall();
    expect(fs.readdirSync(at(".claude", "skills", NAME))).toEqual(["notes.md"]);
    expect(fs.existsSync(at(".codex", "skills", NAME))).toBe(false);
    expect(fs.existsSync(at(".codex", "hooks.json"))).toBe(false);
  });

  it("cleans the copies an uninstall by an earlier Dure left", () => {
    const { at, claude, codex, uninstall } = installed();
    const copies = [claude(".claude.json"), claude("settings.json"), codex("config.toml"), codex("hooks.json")];
    const left = copies.map((file) => fs.readFileSync(file));
    uninstall();
    copies.forEach((file, index) => fs.writeFileSync(file, left[index]));
    expect(fs.existsSync(at(".claude", "dure", "orchestration"))).toBe(false);
    uninstall();
    for (const file of copies) expect(fs.readFileSync(file, "utf8"), file).not.toContain(NAME);
    for (const file of copies) expect(fs.readFileSync(file, "utf8"), file).not.toContain("orchestration-lifecycle");
  });

  it.each([
    ["after the first file it wrote", ".claude.json.next-", 1],
    ["after it set the receipt aside", ".remove-", 1],
    ["after the first account's copy", ".claude.json.next-", 2],
    ["between two copies of one account", ".settings.json.next-", 2],
    ["in the second provider", ".config.toml.next-", 1],
  ])("finishes when it runs again after it was killed %s", (_when, mark, nth) => {
    const person = installed();
    const script = `
import fs from "node:fs";
const rename = fs.renameSync;
let seen = 0;
fs.renameSync = (from, to) => {
  rename(from, to);
  if (\`\${from} \${to}\`.includes(${JSON.stringify(mark)}) && ++seen === ${nth}) process.kill(process.pid, "SIGKILL");
};
const { mutateOrchestrationIntegrations } = await import(${JSON.stringify(INSTALLER)});
mutateOrchestrationIntegrations(${JSON.stringify({ ...person.options, action: "uninstall" })});
`;
    const killed = spawnSync(process.execPath, ["--input-type=module", "-e", script], { encoding: "utf8" });
    expect(killed.signal, killed.stderr).toBe("SIGKILL");
    person.uninstall();
    const left = tree(person.root).filter(([, , content]) => /dure-orchestration|orchestration-lifecycle/.test(content));
    expect(left.map(([file]) => file)).toEqual([]);
    expect(fs.readdirSync(person.at(".claude", "dure"))).toEqual([]);
    expect(readJson(person.at(".claude.json"))).toEqual({ mcpServers: { mine: { command: "mine" } } });
    expect(readJson(person.claude(".claude.json")).oauthAccount).toBeDefined();
  });

  it("waits for a launch that is preparing the account, and says what is left when it doesn't end", async () => {
    const person = installed();
    const lock = person.at(".dure", "accounts", ".overlay-locks", "codex-work.lock");
    fs.mkdirSync(path.dirname(lock), { recursive: true, mode: 0o700 });
    const holder = spawn(
      "python3",
      ["-c", "import fcntl,sys\nf=open(sys.argv[1],'a+')\nfcntl.flock(f,fcntl.LOCK_EX)\nprint('locked',flush=True)\nsys.stdin.read()", lock],
      { stdio: ["pipe", "pipe", "inherit"] },
    );
    const exited = new Promise((resolve) => holder.once("exit", resolve));
    await new Promise((resolve, reject) => {
      holder.stdout.once("data", resolve);
      holder.once("error", reject);
    });
    expect(() => person.uninstall({ sharedStateLockTimeoutMs: 200 })).toThrow(
      /^Dure's entries are still in .*config\.toml \(account codex-work is busy.*hooks\.json .*Run the command again to finish$/,
    );
    expect(codexServers(person.at(".codex", "config.toml"))).toEqual({ mine: { command: "mine" } });
    expect(codexServers(person.codex("config.toml"))[NAME]).toBeDefined();
    holder.stdin.end();
    await exited;
    person.uninstall();
    expect(codexServers(person.codex("config.toml"))).toEqual({ mine: { command: "mine" } });
  }, 20_000);

  it("leaves an account's servers to a Claude that is saving them there, and finishes later", () => {
    const person = installed();
    const file = person.claude(".claude.json");
    const before = fs.readFileSync(file);
    fs.mkdirSync(`${file}.lock`);
    expect(() => person.uninstall({ sharedStateLockTimeoutMs: 200 })).toThrow(
      /^Dure's entries are still in \S*\.claude\.json \(Claude's settings file is busy[^)]*\)\. Run the command again to finish$/,
    );
    expect(fs.readFileSync(file)).toEqual(before);
    expect(fs.readFileSync(person.claude("settings.json"), "utf8")).not.toContain("orchestration-lifecycle");
    expect(fs.existsSync(`${file}.lock`)).toBe(true);
    fs.rmdirSync(`${file}.lock`);
    person.uninstall();
    expect(readJson(file).mcpServers).toEqual({ mine: { command: "mine" } });
    expect(fs.existsSync(`${file}.lock`)).toBe(false);
  });

  it("puts everything back when the payload can't be set aside", () => {
    const person = installed();
    const before = tree(person.root);
    const rename = fs.renameSync;
    const spy = vi.spyOn(fs, "renameSync").mockImplementation((from, to) => {
      if (String(to).includes(".remove-")) throw new Error("no rename");
      rename(from, to);
    });
    try {
      expect(() => person.uninstall()).toThrow("no rename");
    } finally {
      spy.mockRestore();
    }
    expect(tree(person.root)).toEqual(before);
  });

  it("keeps what the provider saved meanwhile, when it has to put the rest back", () => {
    const person = installed();
    const config = person.at(".claude.json");
    const hook = fs.readFileSync(person.at(".claude", "settings.json"), "utf8");
    const rename = fs.renameSync;
    vi.spyOn(fs, "renameSync").mockImplementation((from, to) => {
      rename(from, to);
      if (to === config) writeJson(config, { ...readJson(config), saved: "by Claude" });
      if (String(to).includes("orchestration.remove-")) return;
      if (to === person.at(".claude", "settings.json")) throw new Error("disk full");
    });
    expect(() => person.uninstall({ provider: "claude" })).toThrow("disk full");
    vi.restoreAllMocks();
    expect(readJson(config).saved).toBe("by Claude");
    person.uninstall();
    expect(readJson(config)).toEqual({ mcpServers: { mine: { command: "mine" } }, saved: "by Claude" });
    expect(fs.readFileSync(person.at(".claude", "settings.json"), "utf8")).not.toBe(hook);
  });

  it("reads a file again that the provider wrote while Dure did", () => {
    const person = installed();
    const file = person.claude("settings.json");
    const open = fs.openSync;
    let wrote = false;
    vi.spyOn(fs, "openSync").mockImplementation((name, ...rest) => {
      if (!wrote && String(name).startsWith(path.join(path.dirname(file), ".settings.json.next-"))) {
        wrote = true;
        writeJson(file, { ...readJson(file), saved: "by Claude" });
      }
      return open(name, ...rest);
    });
    person.uninstall();
    expect(wrote).toBe(true);
    expect(readJson(file).saved).toBe("by Claude");
    expect(fs.readFileSync(file, "utf8")).not.toContain("orchestration-lifecycle");
  });

  it("finds an account and an entry that appeared while it waited", () => {
    const person = installed();
    const state = fs.readFileSync(person.claude(".claude.json"));
    const late = person.at(".dure", "accounts", "claude-late");
    const open = fs.openSync;
    let there = false;
    vi.spyOn(fs, "openSync").mockImplementation((name, ...rest) => {
      if (!there && String(name).endsWith("claude-shared-state-v1.lock")) {
        there = true;
        fs.mkdirSync(late);
        fs.writeFileSync(path.join(late, ".claude.json"), state);
      }
      return open(name, ...rest);
    });
    person.uninstall();
    expect(there).toBe(true);
    expect(readJson(path.join(late, ".claude.json")).mcpServers).toEqual({ mine: { command: "mine" } });
  });

  it("leaves a command the person put in front of Dure's hook", () => {
    const person = installed();
    const settings = person.at(".claude", "settings.json");
    const before = readJson(settings);
    const dures = before.hooks.SessionStart.at(-1).hooks[0].command;
    const both = `/usr/local/bin/my-hook; ${dures}`;
    before.hooks.SessionStart.push({ matcher: "", hooks: [{ type: "command", command: both }] });
    writeJson(settings, before);
    person.uninstall();
    expect(readJson(settings).hooks.SessionStart.at(-1).hooks[0].command).toBe(both);
    expect(JSON.stringify(readJson(settings)).split("orchestration-lifecycle.mjs")).toHaveLength(2);
  });

  it.runIf(process.platform === "darwin")("removes nothing when the system locks a file, for either provider", () => {
    const person = installed();
    const locked = person.at(".codex", "hooks.json");
    expect(spawnSync("/usr/bin/chflags", ["uchg", locked]).status).toBe(0);
    try {
      const before = tree(person.root);
      expect(() => person.uninstall()).toThrow(/nothing was removed: .*\.codex\/hooks\.json \(it is locked\)/);
      expect(tree(person.root)).toEqual(before);
    } finally {
      spawnSync("/usr/bin/chflags", ["nouchg", locked]);
    }
  });

  it.skipIf(process.getuid?.() === 0)("removes nothing when the skill's folder can't be written", () => {
    const person = installed();
    const folder = person.at(".codex", "skills", NAME);
    const before = tree(person.root);
    fs.chmodSync(folder, 0o500);
    try {
      expect(() => person.uninstall()).toThrow(/nothing was removed: .*\.codex\/skills\/dure-orchestration\/SKILL\.md/);
      expect(tree(person.root)).toEqual(before);
    } finally {
      fs.chmodSync(folder, 0o700);
    }
  });

  it("goes on with Codex when Claude's can't be finished, and says so", () => {
    const person = installed();
    const remove = fs.rmSync;
    vi.spyOn(fs, "rmSync").mockImplementation((name, ...rest) => {
      if (String(name).startsWith(person.at(".claude", "dure", "orchestration.remove-"))) throw new Error("can't delete");
      remove(name, ...rest);
    });
    expect(() => person.uninstall()).toThrow("can't delete");
    vi.restoreAllMocks();
    expect(codexServers(person.at(".codex", "config.toml"))).toEqual({ mine: { command: "mine" } });
    expect(fs.existsSync(person.at(".codex", "dure", "orchestration"))).toBe(false);
  });

  it("deletes the copy of the settings a killed run left half written, and no other", () => {
    const person = installed();
    const id = "00000000-0000-4000-8000-000000000000";
    const gone = spawnSync(process.execPath, ["-e", ""]).pid;
    const left = person.claude(`.settings.json.next-${gone}-${id}`);
    const writing = person.claude(`.settings.json.next-${process.pid}-${id}`);
    const own = person.claude(".settings.json.next-mine");
    for (const file of [left, writing, own]) fs.writeFileSync(file, "secret");
    person.uninstall();
    expect([left, writing, own].map((file) => fs.existsSync(file))).toEqual([false, true, true]);
  });

  it.each([
    ["claude", ".claude.json", ".claude.json"], ["claude", ".claude/settings.json", "settings.json"],
    ["codex", ".codex/config.toml", "config.toml"], ["codex", ".codex/hooks.json", "hooks.json"],
  ])("takes them out of a copy a first launch of %s still makes of %s", (provider, source, name) => {
    const person = installed();
    const account = person.at(".dure", "accounts", `${provider}-new`);
    const copied = fs.readFileSync(person.at(source));
    let made = false;
    // The launch has read the home, and holds the new account's lock until its
    // copy is there: the uninstall gets the lock only then.
    const open = fs.openSync;
    vi.spyOn(fs, "openSync").mockImplementation((file, ...rest) => {
      if (String(file).endsWith(`${provider}-new.lock`)) {
        fs.writeFileSync(path.join(account, name), copied);
        made = true;
      }
      return open(file, ...rest);
    });
    // The folder comes after the first look at the accounts.
    const rename = fs.renameSync;
    vi.spyOn(fs, "renameSync").mockImplementation((from, to) => {
      fs.mkdirSync(account, { recursive: true });
      return rename(from, to);
    });
    person.uninstall({ provider });
    expect(made).toBe(true);
    expect(fs.readFileSync(path.join(account, name), "utf8")).not.toMatch(/dure-orchestration|orchestration-lifecycle/);
  });

  it("finishes after the home was renamed, and through a folder that became a link", () => {
    const left = (person) => tree(person.root).filter(([file, , content]) =>
      !file.includes(".before-dure-") && /dure-orchestration|orchestration-lifecycle/.test(content)).map(([file]) => file);
    const linked = installed();
    fs.renameSync(linked.at(".claude"), linked.at("dotfiles"));
    fs.symlinkSync("dotfiles", linked.at(".claude"));
    linked.uninstall();
    expect(left(linked)).toEqual([]);

    const renamed = installed();
    const now = `${renamed.root}-renamed`;
    roots.push(now);
    fs.renameSync(renamed.root, now);
    mutateOrchestrationIntegrations({ ...renamed.options, homeDirectory: now, action: "uninstall" });
    expect(left({ root: now })).toEqual([]);
    expect(fs.existsSync(path.join(now, ".codex", "dure", "orchestration"))).toBe(false);
  });

  it("finishes after an update was killed while it replaced the payload, and not while one runs", () => {
    const person = installed();
    const folder = person.at(".claude", "dure");
    const away = (pid) => path.join(folder, `orchestration.previous-${pid}-00000000-0000-4000-8000-000000000000`);
    const { pid: ended } = spawnSync(process.execPath, ["-e", ""]);
    fs.renameSync(path.join(folder, "orchestration"), away(process.pid));
    fs.cpSync(away(process.pid), away(ended), { recursive: true });
    person.uninstall({ provider: "claude" });
    expect(fs.existsSync(person.at(".claude", "skills", NAME))).toBe(false);
    expect(readJson(person.at(".claude.json"))).toEqual({ mcpServers: { mine: { command: "mine" } } });
    expect(fs.readdirSync(folder)).toEqual([path.basename(away(process.pid))]);
  });

  it("says how to go on when its record can't be read, and leaves another record's folder alone", () => {
    const person = installed();
    const folder = person.at(".claude", "dure", "orchestration");
    const receipt = path.join(folder, "install-receipt.json");
    const whole = readJson(receipt);
    const before = tree(person.root).filter(([file]) => file !== receipt);
    fs.writeFileSync(receipt, "");
    expect(() => person.uninstall()).toThrow(`nothing was removed: Dure's record ${receipt} is not valid JSON. Delete the folder ${folder}`);
    expect(tree(person.root).filter(([file]) => file !== receipt)).toEqual(before);
    writeJson(receipt, { ...whole, installRoot: "/elsewhere/tool" });
    expect(() => person.uninstall()).toThrow(/refusing to remove unowned integration root/);
    fs.rmSync(folder, { recursive: true });
    person.uninstall();
    expect(readJson(person.at(".claude.json"))).toEqual({ mcpServers: { mine: { command: "mine" } } });
  });

  it("lets two uninstalls run at once", async () => {
    for (let round = 0; round < 4; round += 1) {
      const person = installed();
      const script = `
const { mutateOrchestrationIntegrations } = await import(${JSON.stringify(INSTALLER)});
mutateOrchestrationIntegrations(${JSON.stringify({ ...person.options, action: "uninstall" })});
`;
      const run = () =>
        new Promise((resolve) => {
          const child = spawn(process.execPath, ["--input-type=module", "-e", script], { stdio: ["ignore", "ignore", "pipe"] });
          let said = "";
          child.stderr.on("data", (text) => {
            said += text;
          });
          child.once("exit", (code) => resolve({ code, said: code === 0 ? "" : said }));
        });
      expect(await Promise.all([run(), run()])).toEqual([{ code: 0, said: "" }, { code: 0, said: "" }]);
      const left = tree(person.root).filter(([file, , content]) =>
        !file.includes(".before-dure-") && /dure-orchestration|orchestration-lifecycle/.test(content));
      expect(left.map(([file]) => file)).toEqual([]);
      expect(codexServers(person.codex("config.toml"))).toEqual({ mine: { command: "mine" } });
    }
  }, 30_000);

  it.each(["claude", "codex"])("finishes when another uninstall of %s runs between any two of its steps", (provider) => {
    const person = home();
    mutateOrchestrationIntegrations({ ...person.options, provider, action: "install" });
    person.sync();
    const before = `${person.root}-before`;
    roots.push(before);
    fs.cpSync(person.root, before, { recursive: true });
    const there = (file) => typeof file === "string" && file.startsWith(person.root);
    let step = 0;
    let steps = 1;
    const trips = [];
    // Waiting for the disk would take most of the time, and isn't the point here.
    vi.spyOn(fs, "fsyncSync").mockImplementation(() => {});
    for (const [name, work] of Object.entries(fs)) {
      if (typeof work !== "function" || !name.endsWith("Sync") || ["cpSync", "fsyncSync"].includes(name)) continue;
      vi.spyOn(fs, name).mockImplementation((...args) => {
        if (step > 0 && there(args[0]) && --step === 0) {
          try {
            person.uninstall({ provider, sharedStateLockTimeoutMs: 1 });
          } catch (error) {
            // It waits for a lock the first one holds, and gives up.
            if (!/is busy/.test(error.message)) trips.push(`the second, at ${name} ${args[0]}: ${error.message}`);
          }
          steps += 1;
        }
        return work.apply(fs, args);
      });
    }
    for (let at = 1; at <= steps; at += 1) {
      fs.rmSync(person.root, { recursive: true });
      fs.cpSync(before, person.root, { recursive: true });
      step = at;
      try {
        person.uninstall({ provider });
      } catch (error) {
        trips.push(`the first, at step ${at}: ${error.message}`);
      }
      step = 0;
      const left = tree(person.root).filter(([file, , content]) =>
        file.includes(provider) && !file.includes(".before-dure-") && /dure-orchestration|orchestration-lifecycle/.test(content));
      if (left.length > 0) trips.push(`left after step ${at}: ${left.map(([file]) => file)}`);
    }
    expect(steps).toBeGreaterThan(50);
    expect(trips).toEqual([]);
  }, 60_000);

  it("names a few files when many can't be changed", () => {
    const person = installed();
    for (const name of ["a", "b", "c", "d"]) {
      fs.mkdirSync(person.at(".dure", "accounts", `claude-${name}`));
      fs.writeFileSync(person.at(".dure", "accounts", `claude-${name}`, ".claude.json"), `${NAME} {`);
    }
    expect(() => person.uninstall({ provider: "claude" })).toThrow(/claude-c\/\.claude\.json \(it is not valid JSON\) and 1 more\. Run/);
  });

  it("leaves the copies alone when a project's integration is removed", () => {
    const person = installed();
    const workspaceRoot = person.at("project");
    fs.mkdirSync(workspaceRoot);
    const project = { ...person.options, global: false, approval: false, workspaceRoot };
    mutateOrchestrationIntegrations({ ...project, action: "install" });
    const before = tree(person.at(".dure", "accounts"));
    mutateOrchestrationIntegrations({ ...project, action: "uninstall" });
    expect(tree(person.at(".dure", "accounts"))).toEqual(before);
  });
});
