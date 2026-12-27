// The docs site publishes docs/public/ minus the paths docs/public/.mintignore
// names (gitignore syntax). A page that shows a file the site leaves out, or
// one that does not exist, still deploys and then shows a broken picture
// (#3187). These rules find every local file a page or snippet references and
// report the ones the site will not serve. Node built-ins only.
import { posix } from "node:path";

/** Whether a path names a page or snippet whose references are checked. */
export function isCheckedDocument(path) {
  return (
    path.endsWith(".mdx") || (path.startsWith("snippets/") && /\.(jsx|mdx|tsx|js)$/.test(path))
  );
}

function globSource(glob) {
  let source = "";
  for (let index = 0; index < glob.length; index += 1) {
    const char = glob[index];
    if (char === "*" && glob[index + 1] === "*") {
      const slashAfter = glob[index + 2] === "/";
      const slashBefore = index === 0 || glob[index - 1] === "/";
      if (slashBefore && slashAfter) {
        source += "(?:.*/)?";
        index += 2;
      } else {
        source += ".*";
        index += 1;
      }
    } else if (char === "*") source += "[^/]*";
    else if (char === "?") source += "[^/]";
    else if (char === "\\" && index + 1 < glob.length) source += `\\${glob[(index += 1)]}`;
    else source += /[.+^${}()|[\]\\]/.test(char) ? `\\${char}` : char;
  }
  return source;
}

/** The rules of a gitignore-syntax file, in order. */
export function ignoreRules(text) {
  const rules = [];
  for (const rawLine of text.split(/\r?\n/)) {
    let line = rawLine.replace(/(?<!\\)\s+$/, "");
    if (!line || line.startsWith("#")) continue;
    const negated = line.startsWith("!");
    if (negated) line = line.slice(1);
    else if (line.startsWith("\\!") || line.startsWith("\\#")) line = line.slice(1);
    const directoryOnly = line.endsWith("/");
    if (directoryOnly) line = line.slice(0, -1);
    const anchored = line.includes("/");
    if (line.startsWith("/")) line = line.slice(1);
    if (!line) continue;
    const pattern = new RegExp(`^${anchored ? "" : "(?:.*/)?"}${globSource(line)}$`);
    rules.push({ negated, directoryOnly, pattern });
  }
  return rules;
}

/**
 * Whether gitignore-style rules leave a file out. As in git, a file inside an
 * ignored directory stays ignored whatever a later rule says about the file.
 */
export function isIgnored(rules, path) {
  const parts = path.split("/");
  for (let depth = 1; depth <= parts.length; depth += 1) {
    const prefix = parts.slice(0, depth).join("/");
    const isDirectory = depth < parts.length;
    let ignored = false;
    for (const rule of rules) {
      if (rule.directoryOnly && !isDirectory) continue;
      if (rule.pattern.test(prefix)) ignored = !rule.negated;
    }
    if (ignored) return true;
  }
  return false;
}

/** The text with code samples blanked out, keeping offsets and line numbers. */
function withoutCode(text) {
  const blank = (match) => match.replace(/[^\n]/g, " ");
  return (
    text
      .replace(/^[ \t]*(`{3,}|~{3,})[^\n]*\n[\s\S]*?^[ \t]*\1[^\n]*$/gm, blank)
      // An inline code span; a JSX template literal (`{`…`}`) is not code.
      .replace(/(?<![{`])(``?)(?!`)[^\n]*?[^`\n]\1(?![`}])/g, blank)
  );
}

const REFERENCE_PATTERNS = [
  // JSX and HTML attributes: src="…", src='…', src={"…"} and src={`…`}.
  /\b(?:src|href|poster|srcSet|srcset)\s*=\s*(?:\{\s*)?(["'`])(?<target>[^"'`\n]+)\1/g,
  // Markdown images and links: ![alt](/file.png) and [text](/file.pdf "title").
  /!?\[[^\]\n]*\]\(\s*<?(?<target>[^)\s>]+)/g,
  // MDX imports: import { X } from "/snippets/x.jsx".
  /^\s*import\s[^\n]*?\bfrom\s+(["'])(?<target>[^"'\n]+)\1/gm,
];

/** Every reference to a local file in a page or snippet, with its line. */
export function localFileReferences(text, { markdown = true } = {}) {
  const source = markdown ? withoutCode(text) : text;
  const references = [];
  for (const pattern of REFERENCE_PATTERNS) {
    for (const match of source.matchAll(pattern)) {
      const raw = match.groups.target.trim();
      // External URLs, protocol-relative URLs, fragments and other schemes.
      if (!/^(?:\/(?!\/)|\.\.?\/)/.test(raw)) continue;
      let target = raw.replace(/[?#].*$/, "");
      const dynamic = target.indexOf("${");
      if (dynamic >= 0) target = target.slice(0, dynamic);
      else if (!/\.[A-Za-z0-9]+$/.test(posix.basename(target))) continue; // a page route
      try {
        target = decodeURI(target);
      } catch {
        // Keep an undecodable reference as written.
      }
      const line = source.slice(0, match.index).split("\n").length;
      references.push({ raw, target, dynamic: dynamic >= 0, line });
    }
  }
  return references.sort((a, b) => a.line - b.line);
}

/**
 * Problems with the local files the published pages and snippets reference.
 * `documents` maps paths relative to the docs root to their text, `files`
 * lists every file under that root, and `mintignore` is the text of its
 * .mintignore. `root` only prefixes the paths in the messages.
 */
export function publicDocAssetProblems({ documents, files, mintignore, root = "docs/public" }) {
  const rules = ignoreRules(mintignore);
  const fileSet = new Set(files);
  const published = files.filter((path) => !isIgnored(rules, path));
  const problems = [];
  for (const [document, text] of Object.entries(documents)) {
    if (!isCheckedDocument(document) || isIgnored(rules, document)) continue;
    const markdown = document.endsWith(".mdx");
    for (const { raw, target, dynamic, line } of localFileReferences(text, {
      markdown,
    })) {
      const where = `${root}/${document}:${line}`;
      const resolved = target.startsWith("/")
        ? posix.normalize(target.slice(1))
        : posix.normalize(posix.join(posix.dirname(document), target));
      if (resolved === ".." || resolved.startsWith("../")) {
        problems.push(
          `${where}: ${raw} points outside ${root}/, which the docs site does not publish.`,
        );
      } else if (dynamic) {
        const prefix = target.endsWith("/") && !resolved.endsWith("/") ? `${resolved}/` : resolved;
        if (!published.some((path) => path.startsWith(prefix))) {
          const reason = files.some((path) => path.startsWith(prefix))
            ? `${root}/.mintignore leaves out every file it can name`
            : `no file under ${root}/ starts with ${prefix}`;
          problems.push(`${where}: ${raw} names no published file: ${reason}.`);
        }
      } else if (!fileSet.has(resolved)) {
        problems.push(`${where}: ${raw} is missing: ${root}/${resolved} does not exist.`);
      } else if (isIgnored(rules, resolved)) {
        problems.push(
          `${where}: ${raw} is left out of the docs site by ${root}/.mintignore, so the page would show a broken file.`,
        );
      }
    }
  }
  return problems;
}
