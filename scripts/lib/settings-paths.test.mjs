import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { settingsPathProblems } from "./settings-paths.mjs";

const read = (path) => readFileSync(path, "utf8");
const check = (text, locale = "en", readFile = read) =>
  settingsPathProblems({ documents: { [`${locale}/guide.mdx`]: text }, readFile });

describe("Settings paths in the public guides", () => {
  it("reports the file, line, old page and available pages, including conditional pages", () => {
    const problems = check("Intro\nOpen **Settings → General → Interface mode**.");
    expect(problems).toHaveLength(1);
    expect(problems[0]).toContain("docs/public/en/guide.mdx:2");
    expect(problems[0]).toContain("Settings → General → Interface mode");
    expect(problems[0]).toContain("Appearance & language");
    expect(problems[0]).toContain("Workspaces");
  });

  it("uses the language of the guide even when the whole path is in English", () => {
    const problems = check("설정 → Agents\nSettings → Phone\n설정 → 휴대폰", "ko");
    expect(problems).toHaveLength(2);
    expect(problems[0]).toContain("에이전트");
    expect(problems[1]).toContain("Settings → Phone");
  });

  it("checks every section on its own page, including tables and links", () => {
    const problems = check(
      "| Settings → Agents → Unknown | [Settings → Agents → Terminal font](/en/settings) |\n" +
      "**Settings → Agents → Agent CLI** and **Settings → Agents → Stats and usage → Status bar**",
    );
    expect(problems).toHaveLength(2);
    expect(problems[0]).toContain("Unknown");
    expect(problems[1]).toContain("Terminal font");
  });

  it("accepts Beta-only controls and conditional pages in translated guides", () => {
    // The modes share every page. Only sections and controls are Beta-only.
    expect(check("**設定 → ワークスペース**、**設定 → 外観と言語 → 区切り線の太さ**", "jp")).toEqual([]);
    expect(check("**设置 → 终端和编辑器 → 仅显示最终回复**", "cn")).toEqual([]);
    expect(check("Settings → Privacy & permissions → macOS permissions")).toEqual([]);
    expect(check("Settings → Terminal & editor → Separator thickness")).toHaveLength(1);
  });

  it("ignores system and GitHub paths without skipping Dure on the same line", () => {
    const problems = check(
      "**System Settings → Privacy & Security → Local Network**, GitHub → Settings → Actions, **Settings → Mobile**",
    );
    expect(problems).toHaveLength(1);
    expect(problems[0]).toContain("Settings → Mobile");
    expect(check("**システム設定 → 一般**", "jp")).toEqual([]);
    expect(check("**시스템 설정 → 일반**", "ko")).toEqual([]);
    expect(check("**系统设置 → 通用**", "cn")).toEqual([]);
  });

  it("follows a locale rename without a change to the checker", () => {
    const renamed = (path) => path === "src/locales/en/settings.ts"
      ? read(path).replace('"Phone"', '"Phones and tablets"')
      : read(path);
    const problems = check("Settings → Phone\nSettings → Phones and tablets", "en", renamed);
    expect(problems).toHaveLength(1);
    expect(problems[0]).toContain("guide.mdx:1");
    expect(problems[0]).toContain("Phones and tablets");
  });

  it("checks the contents of each disclosure, including actions and switches", () => {
    const problems = check([
      "**Settings → Agents → Agent CLI → Automatic account recovery · Beta**",
      "**Settings → Agents → AI provider accounts → Automatic account recovery · Beta**",
      "**Settings → Servers → VM environments → Resume**",
      "**Settings → Storage & updates → Update agents after each update**",
      "**Settings → Agents → AI provider accounts → Status bar**",
    ].join("\n"));
    expect(problems.map((problem) => problem.split(":")[1])).toEqual(["1", "5"]);
  });

  it("handles paths wrapped across lines and individual bold labels", () => {
    const problems = check(
      "Open **Settings → Agents →\nUnknown section**.\n" +
      "**Settings** → **Agents** → **Agent CLI**.\n" +
      "In GitHub, open **Settings → Actions**.",
    );
    expect(problems).toHaveLength(1);
    expect(problems[0]).toContain("guide.mdx:1");
    expect(problems[0]).toContain("Unknown section");
  });

  it("distinguishes prose around a path from a longer obsolete label", () => {
    const problems = check([
      "Open Settings → Agents to change defaults.",
      "Settings → Agents → Agent CLI shows detected tools.",
      "Settings → Agents → Agents",
      "Settings → Agents → Agent CLI setup",
      "In your GitHub repository, go to Settings → Actions → General.",
    ].join("\n"));
    expect(problems.map((problem) => problem.split(":")[1])).toEqual(["3", "4"]);
  });

  it("retains prepositions in labels and reads server actions", () => {
    expect(check([
      "Settings → Storage & updates → Check for updates",
      "Settings → Servers → Pin again…",
      "Settings → Servers → Set up…",
    ].join("\n"))).toEqual([]);
  });

  it("rejects search aliases and a stale control after a valid disclosure", () => {
    for (const path of [
      "Settings → Appearance & language → General",
      "Settings → Privacy & permissions → Privacy and telemetry",
      "Settings → Agents → AI provider accounts → Missing",
      "Settings → Agents → Agent CLI setup",
    ]) expect(check(path), path).toHaveLength(1);
  });
});
