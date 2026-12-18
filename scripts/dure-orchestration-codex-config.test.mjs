import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parse as parseToml } from "smol-toml";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  approvedOrchestrationIntegrationRefreshProviders,
  inspectOrchestrationIntegrations,
  mutateOrchestrationIntegrations,
} from "../cli/lib/orchestration-integration.mjs";
import { assertPersonsKept } from "../cli/lib/codex-dure-server.mjs";
import * as statements from "../cli/lib/toml-statements.mjs";
import { addedServer, droppingComments, keepingComments } from "./lib/codex-config-writers.mjs";

const CLI = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../cli/dure.mjs");
const BEGIN = "# BEGIN DURE ORCHESTRATION MCP";
const END = "# END DURE ORCHESTRATION MCP";
const PERSONS = `# my settings
model = "m" # mine
notes = """
${BEGIN}
not a mark
"""

# about before
[mcp_servers.before]
command = "true"
`;
const ALLOWED = '[mcp_servers.dure-orchestration.tools.ask]\napproval_mode = "approve"\n';
const CODEX = process.env.DURE_TEST_CODEX ?? "codex";
const roots = [];

// Lets a test cut one character too many, which the code itself can't be made to.
vi.mock("../cli/lib/toml-statements.mjs", async (original) => {
  const real = await original();
  return { ...real, tomlStatements: vi.fn(real.tomlStatements) };
});

afterEach(() => {
  vi.restoreAllMocks();
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

function person({ settings = PERSONS, project = false } = {}) {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "dure-codex-config-")));
  roots.push(root);
  const base = project ? path.join(root, "project") : root;
  const config = path.join(base, ".codex", "config.toml");
  fs.mkdirSync(path.dirname(config), { recursive: true });
  if (settings !== null) fs.writeFileSync(config, settings);
  const said = vi.spyOn(process.stderr, "write").mockReturnValue(true);
  const options = {
    cliScriptPath: CLI, channel: "stable", homeDirectory: root, workspaceRoot: base, provider: "codex",
    global: !project, approval: !project,
  };
  const read = () => fs.readFileSync(config, "utf8");
  return {
    root, config, options, read,
    said: () => said.mock.calls.map(([text]) => text).join(""),
    write: (content) => fs.writeFileSync(config, content),
    run: (action) => mutateOrchestrationIntegrations({ ...options, action }),
    status: () => inspectOrchestrationIntegrations(options)[0].status,
    servers: () => parseToml(read()).mcp_servers ?? {},
    keptBeside: () => fs.readdirSync(path.dirname(config)).filter((name) => name.includes(".before-dure-")),
  };
}

/** The lines of `content` that hold something, in order. */
const lines = (content) => content.split("\n").filter((line) => line.trim() !== "");
const block = (content) => content.slice(content.lastIndexOf(BEGIN));

describe("Dure's server in a person's Codex config", () => {
  describe.each([
    ["keeps the comments", keepingComments],
    ["drops the comments in front of a server", droppingComments],
    ["drops them and a key it doesn't know", (content, added) =>
      droppingComments(content, added).replace(/^env_vars = .*"DURE_HOME".*\n/m, "")],
  ])("when a Codex that %s saved another server", (_what, save) => {
    function saved(options) {
      const home = person(options);
      home.run("install");
      const own = new Set(lines(block(home.read())));
      home.write(save(home.read(), `# about github\n${addedServer("github", "my-secret")}`));
      return { ...home, persons: lines(home.read()).filter((line) => !own.has(line)) };
    }
    const without = (content) => lines(content).filter((line) => line !== BEGIN && line !== END);

    it.each([[false], [true]])("update keeps it, in front of Dure's marks (in a project: %s)", (project) => {
      const { run, read, servers, status, persons } = saved({ project });
      run("update");
      expect(servers().github).toEqual({ command: "npx", args: ["github"], env: { GITHUB_TOKEN: "my-secret" } });
      const [before] = read().split(`\n${BEGIN}\n# digest`);
      expect(before).toContain(`# about github\n${addedServer("github", "my-secret")}`);
      expect(without(before)).toEqual(persons);
      expect(block(read())).toMatch(new RegExp(`^${BEGIN}\n# digest: [0-9a-f]{64}\n\\[mcp_servers\\.dure-orchestration\\]\n(?:[a-z_]+ = .*\n){3}${END}\n$`));
      expect(status()).toBe("current");
      const updated = read();
      run("update");
      expect(read()).toBe(updated);
    });

    it("uninstall keeps it and every other line of the person's", () => {
      const { run, read, servers, persons } = saved();
      run("uninstall");
      expect(Object.keys(servers())).toEqual(["before", "github"]);
      expect(servers().github.env).toEqual({ GITHUB_TOKEN: "my-secret" });
      expect(read()).toContain(`# about github\n${addedServer("github", "my-secret")}`);
      expect(without(read())).toEqual(persons);
    });

    it("the refresh Dure does by itself keeps it, or declines and changes nothing", () => {
      const { run, read, servers, options } = saved();
      const before = read();
      if (approvedOrchestrationIntegrationRefreshProviders(options).includes("codex")) {
        run("refresh");
        expect(servers().github.env).toEqual({ GITHUB_TOKEN: "my-secret" });
      } else {
        expect(() => run("refresh")).toThrow(/not safe to refresh/);
        expect(read()).toBe(before);
      }
      expect(servers()["dure-orchestration"]).toBeDefined();
    });
  });

  it("says its integration is current, and refreshes it, when only the person's part changed", () => {
    const { run, read, write, status, options } = person();
    run("install");
    write(keepingComments(read(), addedServer("github", "my-secret")));
    expect(status()).toBe("current");
    expect(approvedOrchestrationIntegrationRefreshProviders(options)).toEqual(["codex"]);
  });

  it.runIf(spawnSync(CODEX, ["--version"]).status === 0)("keeps what the Codex on this computer saves", () => {
    const { root, config, run, read, servers } = person({ settings: '# mine\n[mcp_servers.before]\ncommand = "true"\n' });
    const codex = (...args) =>
      spawnSync(CODEX, args, { env: { PATH: process.env.PATH, HOME: root, CODEX_HOME: path.dirname(config) }, encoding: "utf8" });
    run("install");
    const before = read();
    expect(codex("mcp", "add", "github", "--env", "GITHUB_TOKEN=my-secret", "--", "npx", "github").status).toBe(0);
    const added = addedServer("github", "my-secret");
    // Codex 0.40 drops a key it doesn't know, too.
    const known = (content) => content.replace(/^env_vars = .*\n/m, "");
    expect([keepingComments(before, added), droppingComments(before, added)].map(known)).toContain(known(read()));
    run("update");
    expect(codex("mcp", "list").status).toBe(0);
    expect(codex("mcp", "add", "later", "--", "npx", "later").status).toBe(0);
    run("uninstall");
    expect(codex("mcp", "list").status).toBe(0);
    expect(servers().github.env).toEqual({ GITHUB_TOKEN: "my-secret" });
    expect(Object.keys(servers())).toEqual(["before", "github", "later"]);
  }, 30_000);

  it("keeps on an update what the person set for Dure's server, and as comments when that goes", () => {
    const { run, read, write, servers } = person();
    run("install");
    const own = "enabled = false\n# slow machine\nstartup_timeout_sec = 60\n";
    write(`${read().replace(END, `${own}\n${ALLOWED}${END}`)}\n[mcp_servers.dure-orchestration.tools.send]\napproval_mode = "prompt"\n`);
    run("update");
    expect(servers()["dure-orchestration"]).toMatchObject({
      enabled: false, startup_timeout_sec: 60, tools: { ask: { approval_mode: "approve" }, send: { approval_mode: "prompt" } },
    });
    expect(block(read())).toContain(own);
    const updated = read();
    run("update");
    expect(read()).toBe(updated);
    run("uninstall");
    expect(servers()).toEqual({ before: { command: "true" } });
    expect(read()).toBe(`${PERSONS}\n# enabled = false\n# slow machine\n# startup_timeout_sec = 60\n`);
  });

  // Codex saves what it adds at the end, so a person who types there lands in
  // whatever table Codex wrote last, such as one for a tool of Dure's.
  it.each([
    ["below a tool of Dure's", (content) => content.replace(END, `${ALLOWED}${END}\nmodel_reasoning_effort = "high"`)],
    ["in Dure's own table", (content) => content.replace(END, `${END}\n# mine\nmodel_reasoning_effort = "high"`)],
    ["between two marks", (content) => content.replace(END, `${END}\n${ALLOWED}${BEGIN}\nmodel_reasoning_effort = "high"\n${END}`)],
  ])("keeps what the person typed %s, and the server after it", (_where, type) => {
    for (const action of ["update", "refresh", "uninstall"]) {
      const { run, read, write, servers, options } = person();
      run("install");
      write(`${type(read())}\n${addedServer("github", "my-secret")}`);
      if (action === "refresh") expect(approvedOrchestrationIntegrationRefreshProviders(options)).toEqual(["codex"]);
      run(action);
      expect(servers().github).toEqual({ command: "npx", args: ["github"], env: { GITHUB_TOKEN: "my-secret" } });
      expect(read()).toContain(addedServer("github", "my-secret"));
      expect(read()).toContain('model_reasoning_effort = "high"');
      expect(read().split(END)).toHaveLength(action === "uninstall" ? 1 : 2);
      expect(servers()["dure-orchestration"] === undefined).toBe(action === "uninstall");
    }
  });

  it("keeps the server after a setting typed below a tool of Dure's, the config that broke the first fix of #2552", () => {
    // The first fix took the mark out twice, once alone and once with the table
    // around it, and the second time it cut into [mcp_servers.gh].
    const typed = 'model_reasoning_effort = "high"\n';
    const server = '[mcp_servers.gh]\ncommand = "npx"\nargs = ["gh"]\n';
    for (const action of ["update", "refresh", "uninstall"]) {
      const { run, read, write, servers } = person({ settings: 'model = "m"\n' });
      run("install");
      write(read().replace(`${END}\n`, `\n${ALLOWED}${END}\n${typed}\n${server}`));
      expect(read().endsWith(`[mcp_servers.dure-orchestration.tools.ask]\napproval_mode = "approve"\n${END}\n${typed}\n${server}`)).toBe(true);
      run(action);
      expect(read()).toContain(server);
      expect(servers().gh).toEqual({ command: "npx", args: ["gh"] });
      expect(read()).toContain(action === "uninstall" ? `# ${typed}` : `${ALLOWED}${typed}`);
    }
  });

  it("keeps the person's comment on what they allowed beside it", () => {
    const { run, read, write } = person();
    run("install");
    const allowed = ALLOWED.replace("\n", "\n# I trust this one\n");
    write(read().replace(END, `${allowed}${END}`));
    run("update");
    expect(block(read())).toContain(allowed);
  });

  it("writes nothing when a setting or a comment of the person's would differ", () => {
    const dures = `${BEGIN}\n[mcp_servers.dure-orchestration]\ncommand = "dure"\n${END}\n`;
    const twice = `${PERSONS}\n# about before\n[more]\na = 1\n`;
    expect(assertPersonsKept(`${twice}${dures}`, twice)).toBe(twice);
    for (const after of [
      twice.replace('model = "m"', 'model = "n"'),
      twice.replace('command = "true"\n', ""),
      twice.replace("# about before\n", ""),
      twice.replace("[more]\n", ""),
      twice.replace("not a mark", "changed"),
      twice.replace("a = 1", "a = 1\nb = 2"),
      `[more]\na = 1\n# about before\n${PERSONS.replace(/^.*model.*\n/m, "")}`,
    ]) {
      expect(() => assertPersonsKept(`${twice}${dures}`, after)).toThrow(/without changing your other settings/);
    }
  });

  it.each(["update", "uninstall"])("writes nothing on %s when the cut itself goes wrong", (action) => {
    const { run, read, write, config } = person();
    run("install");
    write(`${read()}\n${addedServer("github", "my-secret")}`);
    const before = read();
    const real = statements.tomlStatements.getMockImplementation();
    statements.tomlStatements.mockImplementation((content) => {
      const found = real(content);
      if (content !== before) return found;
      return { ...found, comments: found.comments.map((comment) => (comment.text === END ? { ...comment, end: comment.end + 2 } : comment)) };
    });
    expect(() => run(action)).toThrow(/config\.toml.*(without changing your other settings|is not valid TOML)/);
    expect(fs.readFileSync(config, "utf8")).toBe(before);
  });

  it("keeps a setting in Dure's table, or stops", () => {
    const dures = `${BEGIN}\n[mcp_servers.dure-orchestration]\ncommand = "dure"\nenabled = false\n${END}\n`;
    expect(() => assertPersonsKept(dures, "")).toThrow(/without changing/);
    expect(assertPersonsKept(dures, "# enabled = false\n")).toBe("# enabled = false\n");
    expect(assertPersonsKept(dures, dures)).toBe(dures);
  });

  it("doesn't take a server for Dure's because a mark is somewhere above it", () => {
    const settings = `[mine]\na = 1\n${BEGIN}\nb = 2\n\n[mcp_servers.dure-orchestration]\ncommand = "other"\n`;
    const { run, read } = person({ settings });
    expect(() => run("install")).toThrow(/already owned/);
    expect(read()).toBe(settings);
  });

  it("keeps a comment between Dure's own lines in front of the marks, and stays the same after that", () => {
    const { run, read, write } = person();
    run("install");
    write(read().replace(/\nargs = /, "\n# my note\nargs = "));
    run("update");
    const updated = read();
    expect(updated.indexOf("# my note")).toBeLessThan(updated.lastIndexOf(BEGIN));
    run("update");
    expect(read()).toBe(updated);
    run("uninstall");
    expect(read()).toBe(`${PERSONS}\n# my note\n`);
  });

  it.each([["mcp_servers = { mine = { command = \"x\" } }\n"], ["mcp_servers = {}\n"]])(
    "doesn't add a table Codex would refuse to %j",
    (settings) => {
      const { run, read, keptBeside } = person({ settings });
      expect(() => run("install")).toThrow(/config\.toml can't be changed: mcp_servers is one value there; write each server/);
      expect(read()).toBe(settings);
      expect(keptBeside()).toEqual([]);
    },
  );

  it.each(["update", "uninstall"])("leaves a config that isn't UTF-8 alone on %s", (action) => {
    const { run, config } = person();
    run("install");
    const bytes = Buffer.concat([Buffer.from([0x23, 0x20, 0xe9, 0x0a]), fs.readFileSync(config)]);
    fs.writeFileSync(config, bytes);
    expect(() => run(action)).toThrow(/config\.toml.* it is not UTF-8 text|config\.toml \(it is not UTF-8 text\)/);
    expect(fs.readFileSync(config).equals(bytes)).toBe(true);
  });

  it("gives back the very bytes after an install and an uninstall, also with Windows line ends", () => {
    for (const settings of [PERSONS, PERSONS.replaceAll("\n", "\r\n"), "\n\n# only a comment\n"]) {
      const { run, read } = person({ settings });
      run("install");
      run("uninstall");
      expect(read().replace(/\r?\n$/, "")).toBe(settings.replace(/\r?\n$/, ""));
    }
  });

  it("clears the mark Codex leaves when the person removes Dure's server there", () => {
    const { run, write, servers, status, read } = person();
    run("install");
    write(`${PERSONS}${END}\n`);
    run("update");
    expect(status()).toBe("current");
    write(`${PERSONS}${END}\n`);
    run("uninstall");
    expect(servers()).toEqual({ before: { command: "true" } });
    expect(read()).toBe(PERSONS);
  });

  it.each([
    ["its own table", '[mcp_servers.dure-orchestration]\ncommand = "other"\n'],
    ["its own table after a lone mark", `${END}\n[mcp_servers."dure-orchestration"]\ncommand = "other"\n`],
    ["keys of the table above", '[mcp_servers]\ndure-orchestration.command = "other"\n'],
  ])("never takes over a server by its name that a person wrote as %s", (_what, settings) => {
    const { run, read, root } = person({ settings });
    expect(() => run("install")).toThrow(/already owned/);
    expect(read()).toBe(settings);
    expect(fs.existsSync(path.join(root, ".codex", "dure", "orchestration"))).toBe(false);
  });

  it.each(["update", "uninstall"])("leaves a config that doesn't parse alone on %s, and says which line", (action) => {
    const { run, read, write, config, keptBeside, root } = person();
    run("install");
    for (const name of keptBeside()) fs.rmSync(path.join(path.dirname(config), name));
    const broken = `${read()}token = "my-secret\n`;
    write(broken);
    expect(() => run(action)).toThrow(new RegExp(`config\\.toml( can't be changed: | \\()line ${broken.split("\n").length - 1} is not valid TOML`));
    expect(read()).toBe(broken);
    expect(keptBeside()).toEqual([]);
    expect(fs.existsSync(path.join(root, ".codex", "dure", "orchestration", "install-receipt.json"))).toBe(true);
  });

  it("keeps one dated copy beside the config before the first change, and the config's permissions", () => {
    const { run, write, config, said, keptBeside } = person();
    fs.chmodSync(config, 0o644);
    run("install");
    const date = new Date().toISOString().slice(0, 10);
    const copy = path.join(path.dirname(config), keptBeside()[0]);
    expect(copy).toMatch(/config\.toml\.before-dure-\d{4}-\d\d-\d\d$/);
    expect(Math.abs(Date.parse(copy.slice(-10)) - Date.parse(date))).toBeLessThanOrEqual(86_400_000);
    expect(said()).toBe(`Kept a copy of ${config} as it was: ${copy}\n`);
    write(`${PERSONS}\n[mcp_servers.more]\ncommand = "more"\n`);
    run("update");
    run("uninstall");
    expect(keptBeside()).toEqual([path.basename(copy)]);
    expect(said().split("\n")).toHaveLength(2);
    expect(fs.readFileSync(copy, "utf8")).toBe(PERSONS);
    if (process.platform !== "win32") {
      expect(fs.statSync(config).mode & 0o777).toBe(0o644);
      expect(fs.statSync(copy).mode & 0o777).toBe(0o600);
    }
  });

  it("makes no copy of a config that isn't there", () => {
    const { run, said, keptBeside } = person({ settings: null });
    run("install");
    expect(keptBeside()).toEqual([]);
    expect(said()).toBe("");
  });
});
