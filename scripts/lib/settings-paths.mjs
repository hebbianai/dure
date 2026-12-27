// The docs job runs before pnpm install. Read the app's literal keys without
// importing React, mounting settings panels or loading a TypeScript compiler.
import { globSync } from "node:fs";

const locales = { en: "en", ko: "ko", jp: "ja", cn: "zh" };
const root = new URL("../../", import.meta.url);
const settings = "src/components/settings";

function catalog(language, read) {
  const entries = new Map();
  for (const file of globSync(`src/locales/${language}/*.ts`, { cwd: root })) {
    const pairs = read(file).matchAll(/^\s*"([^"]+)":\s*("(?:[^"\\]|\\.)*")/gm);
    for (const [, key, value] of pairs) entries.set(key, JSON.parse(value));
  }
  return entries;
}

// A search result can be an old name (e.g. General) or a keyword. Only use
// the sidebar labels from settingsNav. For each page follow the components
// mounted by SettingsDialog, including both sides of mode and platform gates.
function destinations(read) {
  const nav = read(`${settings}/settingsNav.ts`);
  const dialog = read(`${settings}/SettingsDialog.tsx`);
  const components = new Map();
  const files = globSync(`${settings}/*.tsx`, { cwd: root, exclude: ["**/*.test.tsx"] });
  files.push("src/components/team/flows/TeamWorkspacesSettings.tsx", "src/components/agents/AgentUpdateSettingRow.tsx");
  for (const file of files) {
    const source = read(file);
    // Server action buttons look up ui.label in a module-level action table.
    const actions = [...source.matchAll(/\blabel:\s*"([\w.]+)"/g)].map(([, key]) => key);
    for (const [body, name] of source.matchAll(/^(?:export )?function ([A-Z]\w*)\b[\s\S]*?^}$/gm)) {
      components.set(name, { body, actions });
    }
  }

  function controls(body, headings = []) {
    const seen = new Set();
    const keys = new Set(headings);
    function visit(source) {
      for (const [, name] of source.matchAll(/<([A-Z]\w*)\b/g)) {
        if (seen.has(name) || !components.has(name)) continue;
        seen.add(name);
        const component = components.get(name);
        for (const key of component.actions) keys.add(key);
        visit(component.body);
      }
      if (source === body) return; // The dialog also has shortcuts to other pages.
      for (const [, name] of source.matchAll(/<SettingSwitch\s+name="([^"]+)"/g)) {
        keys.add(`settings.${name}.title`);
      }
      for (const [, key] of source.matchAll(/\bt\("([\w.]+)"/g)) keys.add(key);
      // Computed notification titles, provider features and VM actions.
      for (const [, prefix, suffix] of source.matchAll(/\bt\(`([\w.]+)\$\{\w+\}(\.title)?`/g)) {
        keys.add(prefix + "*" + (suffix ?? ""));
      }
    }
    visit(body);
    return keys;
  }

  const panels = new Map();
  for (const [, id, body] of dialog.matchAll(/\{page === "(\w+)" && ([\s\S]*?)(?=\{page === "|$)/g)) {
    const sections = new Map();
    // The dialog maps [route, translated title, render function] to disclosures.
    for (const [, key, content] of body.matchAll(/\["\w+",\s*t\("([^"]+)"\),\s*\(\) => ([^\]]+)\]/g)) {
      sections.set(key, controls(content));
    }
    panels.set(id, { keys: controls(body, sections.keys()), sections });
  }
  const pages = new Map();
  for (const [, id, key] of nav.matchAll(/\bpage\("(\w+)",\s*\w+,\s*t\("([^"]+)"\)/g)) {
    if (!panels.has(id)) throw new Error(`No SettingsDialog panel for ${id}`);
    pages.set(key, panels.get(id));
  }
  if (!pages.size || pages.size !== panels.size) throw new Error("Could not match Settings navigation to the dialog");
  return pages;
}

function translate(pages, strings) {
  function names(keys) {
    const result = new Set();
    for (const key of keys) {
      if (key.includes("*")) {
        const pattern = new RegExp("^" + key.split("*").map(RegExp.escape).join("\\w+") + "$");
        for (const [id, text] of strings) if (pattern.test(id)) result.add(text);
      } else if (strings.has(key)) {
        result.add(strings.get(key));
      }
    }
    return result;
  }

  const result = new Map();
  for (const [key, { keys, sections }] of pages) {
    const page = strings.get(key);
    if (!page) throw new Error(`Missing Settings page translation for ${key}`);
    const children = new Map();
    for (const [title, fields] of sections) children.set(strings.get(title), names(fields));
    result.set(page, { fields: names(keys), children });
  }
  return result;
}

function validPath(language, title, tail) {
  const [page, section, ...rest] = tail.split(/\s*→\s*/);
  const panel = language.pages.get(page);
  if (!panel || title !== language.title) return false;
  if (section === undefined) return true;
  if (section === page) return false;
  const fields = panel.children.get(section) ?? panel.fields;
  return panel.fields.has(section) && rest.every((name) => fields.has(name));
}

// A closing Markdown delimiter bounds most paths. In unformatted English
// instructions, a verb or preposition can start the rest of the sentence.
function pathEnd(text, language, title) {
  const [tail, delimiter] = text.split(/([*`\]|<>.,:;!?。、「」：，；“”])/u, 2);
  if ((delimiter && /[*`\]|]/.test(delimiter)) || validPath(language, title, tail.trim())) return tail.trim();
  return tail.trim().replace(/\s+(?:to|for|shows?|lists?|opens?|lets?|is|has)\s+[^→]*$/, "");
}

export function settingsPathProblems({ documents, readFile }) {
  const pages = destinations(readFile);
  const languages = new Map();
  for (const [dir, language] of Object.entries(locales)) {
    const strings = catalog(language, readFile);
    languages.set(dir, { title: strings.get("settings.dialog.title"), pages: translate(pages, strings) });
  }
  const titles = [...languages.values()].map(({ title }) => RegExp.escape(title));
  const start = new RegExp(`(${titles.join("|")})\\s*→\\s*`, "gu");
  const problems = [];
  for (const [file, text] of Object.entries(documents)) {
    const language = languages.get(file.split("/")[0]);
    if (!language) continue;
    const lines = text.split(/\r?\n/);
    for (let index = 0; index < lines.length; index++) {
      const number = index + 1;
      let line = lines[index];
      while (index + 1 < lines.length && (/→\s*$/.test(line) || /^\s*→/.test(lines[index + 1]))) {
        line += " " + lines[++index];
      }
      const source = line.replace(/(?:\*\*|`)?\s*→\s*(?:\*\*|`)?/g, " → ");
      for (const match of source.matchAll(start)) {
        const before = source.slice(0, match.index).replace(/[*`\[]/g, "").trimEnd();
        if (/(?:System|시스템|システム|系统)$/i.test(before)) continue;
        if (/GitHub(?:'s)?(?: repository)?(?:\s*→|,?\s+(?:open|go to))?$/i.test(before)) continue;
        const tail = pathEnd(source.slice(match.index + match[0].length), language, match[1]);
        if (validPath(language, match[1], tail)) continue;
        problems.push(
          `docs/public/${file}:${number}: unknown Settings path "${match[1]} → ${tail}". ` +
          `Pages: ${[...language.pages.keys()].join(", ")}.`,
        );
      }
    }
  }
  return problems;
}
