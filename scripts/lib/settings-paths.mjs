// The docs job runs before pnpm install, so this reads the names of the
// Settings pages from the sidebar's and the locales' source text.
import { globSync } from "node:fs";

const root = new URL("../../", import.meta.url);
const locales = { en: "en", ko: "ko", jp: "ja", cn: "zh", es: "es", fr: "fr", pt: "pt" };

function pageNames(readFile, sources) {
  const nav = readFile("src/components/settings/settingsNav.ts");
  const keys = [...nav.matchAll(/\bpage\(\s*"\w+",\s*\w+,\s*t\("([^"]+)"\)/g)].map(([, key]) => key);
  if (!keys.length) throw new Error("Found no pages in settingsNav.ts; adjust scripts/lib/settings-paths.mjs to how it lists them now");
  const catalog = (language) => {
    const files = globSync(`src/locales/${language}/*.ts`, { cwd: root });
    const text = files.map((file) => {
      const source = readFile(file);
      sources.push({ file, text: source, locale: language, catalog: true });
      return source;
    }).join("\n");
    const pairs = text.matchAll(/^\s*"([^"]+)":\s*("(?:[^"\\]|\\.)*")/gm);
    return new Map(Array.from(pairs, ([, key, value]) => [key, JSON.parse(value)]));
  };
  const english = catalog("en");
  return new Map(Object.values(locales).map((language) => {
    const strings = language === "en" ? english : catalog(language);
    // Like the app, show English until someone has translated a new page.
    const name = (key) => strings.get(key) ?? english.get(key);
    return [language, { title: name("settings.dialog.title"), pages: keys.map(name) }];
  }));
}

// The settings of another program, named right before the path.
const OTHERS = /(?:System|시스템|システム|系统|macOS|iPhone|iPad|iOS|Android|Windows|VS Code|GitHub(?:'s)?(?: repository)?)(?:\s*→|,?\s+(?:open|go to))?$/i;

/** Check literal paths in guides and catalogs against the sidebar in that language. */
export function settingsPathProblems({ documents, readFile }) {
  const sources = Object.entries(documents).map(([file, text]) => ({
    file: `docs/public/${file}`, text, locale: locales[file.split("/")[0]],
  }));
  const languages = pageNames(readFile, sources);
  for (const locale of ["en", "ko"]) {
    const file = `mobile/src/locales/${locale}.ts`;
    sources.push({ file, text: readFile(file), locale, catalog: true });
  }
  const titles = [...languages.values()].map(({ title }) => RegExp.escape(title)).join("|");
  const problems = [];
  for (const { file, text, locale, catalog } of sources) {
    const language = languages.get(locale);
    if (!language) continue;
    // Bold marks can stand around each name, and a path can wrap after an arrow.
    for (const { 0: start, 1: title, 2: arrow, index } of text.matchAll(new RegExp(`(${titles})[*\`]*\\s*([→›])\\s*[*\`]*`, "gu"))) {
      const before = text.slice(0, index).split("\n").at(-1);
      // Windows microphone permissions and the phone's own Computers page.
      if (catalog && /"(?:agents\.chat\.dictation\.failure\.permissionWindows|home\.quiet\.forgetHint)"/.test(before)) continue;
      if (OTHERS.test(before.replace(/[*`[]/g, "").trimEnd())) continue;
      const rest = text.slice(index + start.length);
      if (catalog && rest.startsWith("{page}")) continue;
      if (title === language.title && language.pages.some((page) => rest.startsWith(page))) continue;
      const named = rest.split(/[*`|\]\n→›".,:;。、，]/u, 1)[0].trim();
      problems.push(
        `${file}:${text.slice(0, index).split("\n").length}: "${title} ${arrow} ${named}" is no Settings page. ` +
        `${language.title} has: ${language.pages.join(", ")}.`,
      );
    }
  }
  return problems;
}
