import { posix } from "node:path";

// A rule can match the file or one of its parent directories. In particular,
// !images/gradients reopens that whole directory after images/*.
function mintIgnoreRules(text) {
  return text.split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith("#"))
    .map((line) => {
      const pattern = line.replace(/^!/, "").replace(/\/$/, "");
      return {
        glob: pattern.includes("/") ? pattern.replace(/^\//, "") : `**/${pattern}`,
        directory: line.endsWith("/"),
        excluded: !line.startsWith("!"),
      };
    });
}

function excluded(file, rules) {
  const parts = file.split("/");
  const paths = parts.map((_, index) => parts.slice(0, index + 1).join("/"));
  return rules.findLast(({ glob, directory }) =>
    paths.some((path) => (!directory || path !== file) && posix.matchesGlob(path, glob)),
  )?.excluded;
}

function withoutCode(source) {
  let fence;
  const lines = source.split(/\r?\n/).map((line) => {
    const marker = line.match(/^\s*(`{3,}|~{3,})/)?.[1];
    if (fence) {
      if (marker?.startsWith(fence) && line.trim() === marker) fence = undefined;
      return "";
    }
    fence = marker;
    return marker ? "" : line;
  });
  // Keep line numbers intact even for code spans that wrap.
  return lines.join("\n").replace(/(`+)[\s\S]*?\1/g, (span) => span.replace(/[^\n]/g, " "));
}

function* assetReferences(source) {
  const prose = withoutCode(source);
  const src = /(?<![\w-])src\s*=\s*(?:["']([^"']+)["']|\{\s*["']([^"']+)["']\s*\})/g;
  const link = /\[[^\]\n]*\]\(\s*(?:<([^>]+)>|((?:[^\s()]|\([^()]*\))+))/g;
  for (const pattern of [src, link]) {
    for (const match of prose.matchAll(pattern)) {
      const url = match[1] ?? match[2];
      if (/^(?:[a-z][\w+.-]*:|\/\/)/i.test(url)) continue;
      let [path] = url.split(/[?#]/);
      try {
        path = decodeURIComponent(path);
      } catch {
        // A literal percent sign can be part of a filename.
      }
      if (!posix.extname(path)) continue; // Page routes have no file extension.
      yield { url, path, line: prose.slice(0, match.index).split("\n").length };
    }
  }
}

/** File names are relative to the public docs root, with URL separators. */
export function publicDocAssetProblems({ files, read }) {
  const rules = mintIgnoreRules(read(".mintignore"));
  const assets = new Set(files);
  const problems = [];
  for (const file of files) {
    if (!file.endsWith(".mdx") && !file.startsWith("snippets/")) continue;
    if (excluded(file, rules)) continue;
    for (const { url, path, line } of assetReferences(read(file))) {
      const base = path.startsWith("/") ? "." : posix.dirname(file);
      const asset = posix.join(base, path);
      const location = `docs/public/${file}:${line}: ${url}`;
      if (excluded(asset, rules)) {
        problems.push(`${location} is excluded by .mintignore.`);
      } else if (!assets.has(asset)) {
        problems.push(`${location} is missing.`);
      }
    }
  }
  return problems;
}
