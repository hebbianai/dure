import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { settingsPathProblems } from "./settings-paths.mjs";

const read = (path) => readFileSync(path, "utf8");
const check = (text, locale = "en", readFile = read) =>
  settingsPathProblems({ documents: { [`${locale}/guide.mdx`]: text }, readFile });

describe("Settings paths in the public guides", () => {
  it("reports the file, line, old page and the pages there are", () => {
    const problems = check("Intro\nOpen **Settings → General → Interface mode**.");
    expect(problems).toHaveLength(1);
    expect(problems[0]).toContain('docs/public/en/guide.mdx:2: "Settings → General"');
    expect(problems[0]).toContain("Appearance & language");
    expect(problems[0]).toContain("Workspaces");
  });

  it("wants the names in the language of the guide", () => {
    const problems = check("설정 → Agents\nSettings → Phone\n설정 → 휴대폰", "ko");
    expect(problems).toHaveLength(2);
    expect(problems[0]).toContain("에이전트");
    expect(problems[1]).toContain("Settings → Phone");
  });

  it.each([
    ["en", "Open Settings → Agents and then choose. [Settings → Phone](/en/settings), **Settings** → **Servers** → **VM environments**, Settings →\nNotifications."],
    ["ko", "설정 → 에이전트에서 바꿉니다. | 설정 → 화면 및 언어 → 테마 |"],
    ["jp", "設定 → エージェントで選びます。**設定 → ワークスペース**"],
    ["cn", "在设置 → 代理中更改。**设置 → 终端和编辑器**"],
  ])("accepts current pages in prose, links, tables and bold in %s", (locale, text) => {
    expect(check(text, locale)).toEqual([]);
  });

  it("leaves other programs' settings alone, also beside Dure's on one line", () => {
    const problems = check(
      "**System Settings → Privacy & Security**, GitHub → Settings → Actions, iPhone **Settings → Dure**, **Settings → Mobile**",
    );
    expect(problems).toHaveLength(1);
    expect(problems[0]).toContain("Settings → Mobile");
    expect(check("In VS Code, open Settings → Extensions. In your GitHub repository, go to Settings → Actions.")).toEqual([]);
    expect(check("**시스템 설정 → 일반**", "ko")).toEqual([]);
    expect(check("**システム設定 → 一般**", "jp")).toEqual([]);
    expect(check("**系统设置 → 通用**", "cn")).toEqual([]);
  });

  it("checks literal paths in the app and phone catalogs, leaving slots and system settings alone", () => {
    const stale = (file) => {
      const text = read(file);
      if (file === "src/locales/es/settings.ts") return text + '\n  "old": "Configuración → Cuentas.",';
      if (file === "mobile/src/locales/ko.ts") return text + '\n  "old": "설정 › 모바일 연결",';
      return text;
    };
    const problems = check("Settings › Phone", "en", stale);
    expect(problems).toHaveLength(2);
    expect(problems.join("\n")).toContain("src/locales/es/settings.ts:");
    expect(problems.join("\n")).toContain("mobile/src/locales/ko.ts:");
  });

  it("follows a renamed page", () => {
    const renamed = (path) => path === "src/locales/en/settings.ts"
      ? read(path).replace('"Phone"', '"Mobile devices"') : read(path);
    const problems = check("Settings → Phone\nSettings → Mobile devices", "en", renamed);
    // The phone's own English texts name the page too.
    const named = read("mobile/src/locales/en.ts").match(/Settings [→›] Phone\b/g) ?? [];
    expect(named.length).toBeGreaterThan(0);
    expect(problems).toHaveLength(1 + named.length);
    expect(problems[0]).toContain("guide.mdx:1");
    for (const problem of problems.slice(1)) expect(problem).toContain("mobile/src/locales/en.ts:");
  });

  it("takes the English name of a new page that isn't translated yet", () => {
    const added = (path) => {
      const text = read(path);
      if (path.endsWith("settingsNav.ts")) return `${text}\npage("labs", Flask, t("settings.nav.labs"))`;
      return path === "src/locales/en/settings.ts" ? `${text}\n\t"settings.nav.labs": "Labs",` : text;
    };
    expect(check("설정 → Labs\n설정 → 휴대폰", "ko", added)).toEqual([]);
  });
});
