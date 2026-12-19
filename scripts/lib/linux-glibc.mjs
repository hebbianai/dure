// Which glibc a Linux executable needs.
import { execFileSync } from "node:child_process";
import path from "node:path";

const readelf = (file) =>
  execFileSync("readelf", ["-W", "--version-info", "--dyn-syms", file], {
    encoding: "utf8",
    env: { ...process.env, LC_ALL: "C" },
    maxBuffer: 64 * 1024 * 1024,
  });

const numbered = (version) => /^GLIBC_(\d+)\.(\d+)/.exec(version)?.slice(1).map(Number);

/** Throws unless the executable starts with glibc `maximum` ([major, minor]),
 * naming it, what it needs and the symbols that need it. A static one needs
 * none. `said` is what readelf says of it. */
export function requireGlibcAtMost(file, maximum, said = readelf(file)) {
  // readelf says at least that a static program has no versions.
  if (!said.trim()) throw new Error(`readelf said nothing about ${path.basename(file)}`);
  const newer = (version) => {
    const [major, minor] = numbered(version) ?? [];
    // A need without a number, such as GLIBC_ABI_DT_RELR, is a loader's
    // feature that came after every version Dure supports.
    return major === undefined || major > maximum[0] || (major === maximum[0] && minor > maximum[1]);
  };
  const needs = new Map();
  for (const [, version] of said.matchAll(/\bName: (GLIBC_\S+)/g)) {
    if (newer(version)) needs.set(version, []);
  }
  for (const [, symbol, version] of said.matchAll(/\bUND (\S+?)@+(GLIBC_[^\s(]+)/g)) {
    if (newer(version)) needs.set(version, [...(needs.get(version) ?? []), symbol]);
  }
  if (needs.size === 0) return;
  const what = [...needs].map(([version, symbols]) =>
    symbols.length === 0 ? version : `${version} for ${symbols.slice(0, 5).join(", ")}${symbols.length > 5 ? ` and ${symbols.length - 5} more` : ""}`);
  throw new Error(`${path.basename(file)} must start with glibc ${maximum.join(".")}, but it needs ${what.join("; ")}`);
}
