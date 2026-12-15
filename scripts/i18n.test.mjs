import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import { runI18n } from "./i18n.mjs";

const REPO_ROOT = fileURLToPath(new URL("..", import.meta.url));

const catalog = (name, entries) =>
  `export const ${name}: Record<string, string> = {\n${entries
    .map(([id, text]) => `\t${JSON.stringify(id)}: ${JSON.stringify(text)},\n`)
    .join("")}};\n`;

const scratchRepos = [];
afterEach(() => {
  for (const repo of scratchRepos.splice(0)) rmSync(repo, { recursive: true, force: true });
});

/** A repository with the desktop's fragment layout and the phone's one file. */
function scratchRepo() {
  const repo = mkdtempSync(join(tmpdir(), "i18n-command-"));
  scratchRepos.push(repo);
  const files = {
    "src/locales/en/agents.ts": catalog("agents", [
      ["agents.chat.send", "Send"],
      ["agents.list.empty", "No agents"],
    ]),
    "src/locales/en/settings.ts": catalog("settings", [["settings.title", "Settings"]]),
    "src/locales/ko/agents.ts": catalog("agents", [
      ["agents.chat.send", "보내기"],
      ["agents.list.empty", "에이전트 없음"],
    ]),
    "src/locales/zh/agents.ts": catalog("agents", [
      ["agents.chat.send", "发送"],
      ["agents.list.empty", "没有代理"],
    ]),
    "src/locales/pending-translations.json": "[]\n",
    "mobile/src/locales/en.ts": catalog("en", [["chat.copyCode", "Copy code"]]),
    "mobile/src/locales/ko.ts": catalog("ko", [["chat.copyCode", "코드 복사"]]),
  };
  for (const [path, text] of Object.entries(files)) {
    mkdirSync(join(repo, path, ".."), { recursive: true });
    writeFileSync(join(repo, path), text);
  }
  return repo;
}

const read = (repo, path) => readFileSync(join(repo, path), "utf8");

describe("pnpm i18n:add", () => {
  it("writes English beside the nearest IDs and lists the ID as pending", () => {
    const repo = scratchRepo();
    expect(runI18n(["add", "agents.chat.stop", 'Stop "now"'], repo)).toBe(
      "Added agents.chat.stop to src/locales/en/agents.ts and listed it in src/locales/pending-translations.json. The app shows the English text in every language until a maintainer translates it.",
    );
    expect(read(repo, "src/locales/en/agents.ts")).toBe(
      catalog("agents", [
        ["agents.chat.send", "Send"],
        ["agents.chat.stop", 'Stop "now"'],
        ["agents.list.empty", "No agents"],
      ]),
    );
    expect(JSON.parse(read(repo, "src/locales/pending-translations.json"))).toEqual([
      "agents.chat.stop",
    ]);
    expect(read(repo, "src/locales/ko/agents.ts")).not.toContain("agents.chat.stop");
  });

  it("edits the phone's catalog with --phone", () => {
    const repo = scratchRepo();
    runI18n(["add", "--phone", "chat.copyLink", "Copy link"], repo);
    expect(read(repo, "mobile/src/locales/en.ts")).toContain(
      '\t"chat.copyCode": "Copy code",\n\t"chat.copyLink": "Copy link",\n',
    );
    expect(JSON.parse(read(repo, "mobile/src/locales/pending-translations.json"))).toEqual([
      "chat.copyLink",
    ]);
  });

  it("needs --file for a namespace no English file has yet, however the path is written", () => {
    const repo = scratchRepo();
    expect(() => runI18n(["add", "team.title", "Team"], repo)).toThrow(
      'No English file has an ID that starts with "team." yet. Name one with --file:\n  src/locales/en/agents.ts\n  src/locales/en/settings.ts',
    );
    runI18n(["add", "--file", "./src/locales/en/settings.ts", "team.title", "Team"], repo);
    runI18n(["add", "--file", "src\\locales\\en\\settings.ts", "team.members", "Members"], repo);
    expect(read(repo, "src/locales/en/settings.ts")).toContain(
      '\t"team.title": "Team",\n\t"team.members": "Members",\n',
    );
  });

  it("puts any new phone ID in the phone's one English file", () => {
    const repo = scratchRepo();
    runI18n(["add", "--phone", "pairing.title", "Pair"], repo);
    expect(read(repo, "mobile/src/locales/en.ts")).toContain('\t"pairing.title": "Pair",\n');
  });

  it("refuses an ID that is not semantic or already has English", () => {
    const repo = scratchRepo();
    expect(() => runI18n(["add", "Send now", "Send now"], repo)).toThrow(/is not a semantic ID/);
    expect(() => runI18n(["add", "agents.chat.send", "Send"], repo)).toThrow(
      "agents.chat.send is already in src/locales/en/agents.ts. Change its English there.",
    );
    expect(() => runI18n(["add", "agents.chat.stop"], repo)).toThrow(/^Usage:/);
  });

  it("refuses an ID an English file spreads in from JSON", () => {
    const repo = scratchRepo();
    writeFileSync(join(repo, "src/quit.en.json"), '{ "app.quit.title": "Quit?" }');
    writeFileSync(
      join(repo, "src/locales/en/app.ts"),
      `import quit from "../../quit.en.json";\n\nexport const app: Record<string, string> = {\n\t...quit,\n\t"app.name": "Dure",\n};\n`,
    );
    expect(() => runI18n(["add", "app.quit.title", "Quit"], repo)).toThrow(
      "app.quit.title is already in src/locales/en/app.ts. Change its English there.",
    );
  });
});

describe("pnpm i18n:remove", () => {
  it("deletes an ID from every language and from the pending list", () => {
    const repo = scratchRepo();
    runI18n(["add", "agents.chat.stop", "Stop"], repo);
    expect(runI18n(["remove", "agents.chat.send"], repo)).toBe(
      "Removed agents.chat.send from:\n  src/locales/en/agents.ts\n  src/locales/zh/agents.ts\n  src/locales/ko/agents.ts",
    );
    expect(read(repo, "src/locales/ko/agents.ts")).toBe(
      catalog("agents", [["agents.list.empty", "에이전트 없음"]]),
    );
    runI18n(["remove", "agents.chat.stop"], repo);
    expect(read(repo, "src/locales/pending-translations.json")).toBe("[]\n");
    expect(() => runI18n(["remove", "agents.chat.stop"], repo)).toThrow(
      "No catalog has agents.chat.stop.",
    );
  });

  it("changes no file when one of them cannot be edited, and names it", () => {
    const repo = scratchRepo();
    writeFileSync(
      join(repo, "src/locales/zh/agents.ts"),
      'export const agents: Record<string, string> = {\n\t"agents.chat.send": "发送", "agents.list.empty": "没有代理",\n};\n',
    );
    const english = read(repo, "src/locales/en/agents.ts");
    expect(() => runI18n(["remove", "agents.chat.send"], repo)).toThrow(
      "src/locales/zh/agents.ts: agents.chat.send shares its line with other code",
    );
    expect(read(repo, "src/locales/en/agents.ts")).toBe(english);
  });
});

describe("the command line", () => {
  it("runs under plain node, which loads the catalog modules it shares with the gates", () => {
    const result = spawnSync(process.execPath, ["scripts/i18n.mjs", "add", "Not an ID", "x"], {
      cwd: REPO_ROOT,
      encoding: "utf8",
    });
    expect(result.stderr).toContain('"Not an ID" is not a semantic ID.');
    expect(result.status).toBe(1);
  });
});
