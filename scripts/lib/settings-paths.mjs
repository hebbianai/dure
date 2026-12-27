// The docs job runs before pnpm install, so this reads the names of the
// Settings pages from the sidebar's and the locales' source text.
import { globSync } from "node:fs";

const root = new URL("../../", import.meta.url);
const locales = { en: "en", ko: "ko", jp: "ja", cn: "zh" };

function pageNames(readFile) {
  const nav = readFile("src/components/settings/settingsNav.ts");
  const keys = [...nav.matchAll(/\bpage\(\s*"\w+",\s*\w+,\s*t\("([^"]+)"\)/g)].map(([, key]) => key);
  if (!keys.length) throw new Error("Found no pages in settingsNav.ts; adjust scripts/lib/settings-paths.mjs to how it lists them now");
  const catalog = (language) => {
    const text = globSync(`src/locales/${language}/*.ts`, { cwd: root }).map(readFile).join("\n");
    const pairs = text.matchAll(/^\s*"([^"]+)":\s*("(?:[^"\\]|\\.)*")/gm);
    return new Map(Array.from(pairs, ([, key, value]) => [key, JSON.parse(value)]));
  };
  const english = catalog("en");
  return new Map(Object.entries(locales).map(([folder, language]) => {
    const strings = catalog(language);
    // Like the app, show English until someone has translated a new page.
    const name = (key) => strings.get(key) ?? english.get(key);
    return [folder, { title: name("settings.dialog.title"), pages: keys.map(name) }];
  }));
}

// The settings of another program, named right before the path.
const OTHERS = /(?:System|시스템|システム|系统|macOS|iPhone|iPad|iOS|Android|Windows|VS Code|GitHub(?:'s)?(?: repository)?)(?:\s*→|,?\s+(?:open|go to))?$/i;

/** Each `Settings → X` in a public guide names a page the app has, in the guide's language. */
export function settingsPathProblems({ documents, readFile }) {
  const languages = pageNames(readFile);
  const titles = [...languages.values()].map(({ title }) => RegExp.escape(title)).join("|");
  const problems = [];
  for (const [file, text] of Object.entries(documents)) {
    const language = languages.get(file.split("/")[0]);
    if (!language) continue;
    // Bold marks can stand around each name, and a path can wrap after an arrow.
    for (const { 0: start, 1: title, index } of text.matchAll(new RegExp(`(${titles})[*\`]*\\s*→\\s*[*\`]*`, "gu"))) {
      if (OTHERS.test(text.slice(0, index).split("\n").at(-1).replace(/[*`[]/g, "").trimEnd())) continue;
      const rest = text.slice(index + start.length);
      if (title === language.title && language.pages.some((page) => rest.startsWith(page))) continue;
      const named = rest.split(/[*`|\]\n→.,:;。、，]/u, 1)[0].trim();
      problems.push(
        `docs/public/${file}:${text.slice(0, index).split("\n").length}: "${title} → ${named}" is no Settings page. ` +
        `${language.title} has: ${language.pages.join(", ")}.`,
      );
    }
  }
  return problems;
}
