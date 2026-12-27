// The release workflow advances these manifests as one version set.
// DURE_BUILD_ID distinguishes source revisions within that package version.
import { readFileSync, writeFileSync } from "node:fs";

export const VERSION_FILES = [
  { path: "package.json", kind: "json" },
  { path: "cli/package.json", kind: "json" },
  { path: "src-tauri/tauri.conf.json", kind: "json" },
  { path: "src-tauri/Cargo.toml", kind: "cargo-package" },
  { path: "hmux/Cargo.toml", kind: "cargo-workspace" },
];

const SEMVER = /^\d+\.\d+\.\d+$/;

export function parseVersion(text) {
  if (!SEMVER.test(text)) throw new Error(`not a plain semver: ${text}`);
  return text.split(".").map(Number);
}

/** Whether a ref name has the shape of a release tag, such as v0.2.84. */
export function isReleaseTag(tag) {
  return /^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(tag) && tag.trim() === tag;
}

/** Negative, zero or positive as plain semver `left` is older than, equal to
 * or newer than `right`. */
export function compareVersions(left, right) {
  const a = parseVersion(left);
  const b = parseVersion(right);
  const index = a.findIndex((value, position) => value !== b[position]);
  return index < 0 ? 0 : a[index] - b[index];
}

/** The newer of two plain semver versions. A missing `other` leaves `version`. */
export function laterVersion(version, other) {
  if (other === null || other === undefined || other === "") {
    parseVersion(version);
    return version;
  }
  return compareVersions(other, version) > 0 ? other : version;
}

export function bump(version, kind) {
  const [major, minor, patch] = parseVersion(version);
  if (kind === "patch") return `${major}.${minor}.${patch + 1}`;
  if (kind === "minor") return `${major}.${minor + 1}.0`;
  throw new Error(`unsupported bump kind: ${kind} (patch|minor only)`);
}

export function readVersion(file, root = ".") {
  const text = readFileSync(`${root}/${file.path}`, "utf8");
  return readVersionText(file, text);
}

export function readVersionText(file, text) {
  if (file.kind === "json") {
    const value = JSON.parse(text).version;
    if (typeof value !== "string") throw new Error(`${file.path}: no version field`);
    return value;
  }
  // Cargo.toml: only the version key of the first [package] or [workspace.package] section.
  const section = file.kind === "cargo-package" ? "[package]" : "[workspace.package]";
  const match = sectionBody(text, section).match(/^version\s*=\s*"([^"]+)"/m);
  if (!match) throw new Error(`${file.path}: no version in ${section}`);
  return match[1];
}

export function writeVersion(file, next, root = ".") {
  const path = `${root}/${file.path}`;
  const text = readFileSync(path, "utf8");
  writeFileSync(path, replaceVersion(file, text, next));
}

/** Replace only the manifest's version field, preserving every unrelated byte. */
export function replaceVersion(file, text, next) {
  parseVersion(next);
  if (file.kind === "json") {
    const updated = text.replace(
      /("version"\s*:\s*")[^"]+(")/,
      `$1${next}$2`,
    );
    if (JSON.parse(updated).version !== next) throw new Error("release_version_field_not_updated: " + file.path);
    return updated;
  }
  const section = file.kind === "cargo-package" ? "[package]" : "[workspace.package]";
  const body = sectionBody(text, section);
  const updatedBody = body.replace(/^(version\s*=\s*")[^"]+(")/m, `$1${next}$2`);
  return text.replace(body, updatedBody);
}

function sectionBody(text, header) {
  const start = text.indexOf(header);
  if (start < 0) throw new Error(`section ${header} not found`);
  const rest = text.slice(start + header.length);
  const end = rest.search(/^\[/m);
  return end < 0 ? rest : rest.slice(0, end);
}

/** Checks that the five files agree on one version and returns it. */
export function readUnifiedVersion(root = ".") {
  const versions = VERSION_FILES.map((file) => ({ file: file.path, version: readVersion(file, root) }));
  const unique = [...new Set(versions.map((v) => v.version))];
  if (unique.length !== 1) {
    const detail = versions.map((v) => `${v.file}=${v.version}`).join(", ");
    throw new Error(`versions differ: ${detail}`);
  }
  return unique[0];
}
