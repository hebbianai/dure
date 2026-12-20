import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import { OLDER_READER_LIMITS } from "../cli/lib/older-readers.mjs";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import {
  publishedReleaseNotes,
  releaseCompatibilityNotes,
  releaseSource,
} from "./lib/release-notes.mjs";

const CAPABILITIES_NOTE =
  "An agent session or app older than 0.2.94 stops reaching this backend until it is restarted or updated.";
const CATALOG_NOTE =
  "An agent session or app older than 0.2.94 on a computer with many backend profiles stops reading them until it is restarted or updated.";
const DURE_TAG_NOTE =
  "Dure Tag (the Slack connection) is removed in a following version: talk with your agents in Work or Channels instead, and if your team depends on it, tell us with Send feedback in the app or at https://github.com/hebbianai/dure/issues.";

/** A release before 0.3.0, whose notes only the older-reader notes apply to. */
const OLDER = "0.2.156";
/** A source as the notes read it: whether it has #1812's catalog writer, and
 * how many capabilities it advertises. */
const source = ({ catalogWriter = false, capabilities = 126 } = {}) => ({
  contains: () => catalogWriter,
  advertisedCapabilities: () => capabilities,
});
/** Notes a release was published with, as an operator may have edited them. */
const said = (...notes) => `Dure v0.2.122 Public Beta.\n\nCompatibility:\n${notes.map((note) => `- ${note}\n`).join("")}`;

describe("release compatibility notes", () => {
  it("says the catalog note until a published release has said it", () => {
    expect(releaseCompatibilityNotes(source({ catalogWriter: true }), [said()], OLDER)).toEqual([CATALOG_NOTE]);
    expect(releaseCompatibilityNotes(source({ catalogWriter: true }), [said(), said(CATALOG_NOTE)], OLDER)).toEqual(
      [],
    );
    expect(releaseCompatibilityNotes(source(), [], OLDER)).toEqual([]);
  });

  it("says the capability note once the source advertises more than readers before 0.2.94 accept", () => {
    const limit = OLDER_READER_LIMITS.capabilities;
    const at = (capabilities) => source({ catalogWriter: true, capabilities });
    const published = [said(CATALOG_NOTE)];
    expect(releaseCompatibilityNotes(at(limit), published, OLDER)).toEqual([]);
    expect(releaseCompatibilityNotes(at(limit + 1), published, OLDER)).toEqual([CAPABILITIES_NOTE]);
    expect(releaseCompatibilityNotes(at(limit + 2), [...published, said(CAPABILITIES_NOTE)], OLDER)).toEqual([]);
  });

  it("says every note that applies when no release has said any", () => {
    const current = source({ catalogWriter: true, capabilities: OLDER_READER_LIMITS.capabilities + 1 });
    expect(releaseCompatibilityNotes(current, [], OLDER)).toEqual([CATALOG_NOTE, CAPABILITIES_NOTE]);
    expect(releaseCompatibilityNotes(current, [], "0.3.0")).toEqual([CATALOG_NOTE, CAPABILITIES_NOTE, DURE_TAG_NOTE]);
  });

  it("says from 0.3.0 on, once, that Dure Tag is removed in a following version (#2969)", () => {
    const published = [said(CATALOG_NOTE)];
    const notes = (version, already = published) =>
      releaseCompatibilityNotes(source({ catalogWriter: true }), already, version);
    expect(notes(OLDER)).toEqual([]);
    expect(notes("0.3.0")).toEqual([DURE_TAG_NOTE]);
    // A 0.3.0 that went out without it leaves it to the next release.
    expect(notes("0.3.1")).toEqual([DURE_TAG_NOTE]);
    expect(notes("0.3.1", [...published, said(DURE_TAG_NOTE)])).toEqual([]);
  });

  it("refuses a version that isn't plain semver rather than leave a note out", () => {
    for (const version of [undefined, "", "v0.3.0", "0.3.0-beta.1"]) {
      expect(() => releaseCompatibilityNotes(source(), [], version)).toThrow("not a plain semver");
    }
  });
});

describe("the notes of published releases", () => {
  const route = (page) => `repos/hebbianai/dure/releases?per_page=100&page=${page}`;
  const entry = (draft, body) => ({ draft, body });

  it("reads every page and leaves drafts out", () => {
    const pages = {
      [route(1)]: [entry(false, "one"), entry(true, CATALOG_NOTE), ...Array.from({ length: 98 }, () => entry(false, "x"))],
      [route(2)]: [entry(false, "two"), entry(false, null)],
    };
    const notes = publishedReleaseNotes((path) => pages[path]);
    expect(notes).toHaveLength(101);
    expect(notes.slice(0, 1).concat(notes.slice(-2))).toEqual(["one", "two", ""]);
    expect(notes).not.toContain(CATALOG_NOTE);
  });

  it("refuses a listing it can't read", () => {
    expect(() => publishedReleaseNotes(() => null)).toThrow("release_listing_invalid");
    const full = Array.from({ length: 100 }, () => entry(false, "x"));
    expect(() => publishedReleaseNotes(() => full)).toThrow("release_listing_incomplete");
  });
});

describe("a release source read from git", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-notes-"));
  afterAll(() => fs.rmSync(root, { recursive: true, force: true }));
  const repository = path.join(root, "repository");
  const env = withoutLocalGitOverrides();
  const git = (cwd, ...argv) =>
    execFileSync("git", argv, { cwd, env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
  const commit = (capabilities) => {
    const manifest = path.join(repository, "cli/lib/control-plane-build-identity.json");
    fs.mkdirSync(path.dirname(manifest), { recursive: true });
    const names = Array.from({ length: capabilities }, (_, index) => `test.c${index}.v1`);
    fs.writeFileSync(manifest, JSON.stringify({ identity: { capabilities: names } }));
    git(repository, "add", ".");
    git(repository, "-c", "commit.gpgsign=false", "commit", "--quiet", "-m", `${capabilities} capabilities`);
    return git(repository, "rev-parse", "HEAD");
  };
  fs.mkdirSync(repository);
  git(repository, "init", "--quiet", "--initial-branch=main");
  git(repository, "config", "core.hooksPath", "/dev/null");
  git(repository, "config", "user.name", "Release notes test");
  git(repository, "config", "user.email", "release-notes@example.test");
  const older = commit(OLDER_READER_LIMITS.capabilities);
  const newer = commit(OLDER_READER_LIMITS.capabilities + 1);
  const read = (sha, cwd = repository) => releaseSource(sha, { cwd, env });

  it("counts the capabilities its control-plane manifest lists", () => {
    expect(read(older).advertisedCapabilities()).toBe(OLDER_READER_LIMITS.capabilities);
    expect(read(newer).advertisedCapabilities()).toBe(OLDER_READER_LIMITS.capabilities + 1);
    expect(releaseCompatibilityNotes(read(newer), [], OLDER)).toContain(CAPABILITIES_NOTE);
  });

  it("contains the commits in its history and no commit a full checkout lacks", () => {
    expect(read(newer).contains(older)).toBe(true);
    expect(read(older).contains(newer)).toBe(false);
    expect(read(newer).contains("0".repeat(40))).toBe(false);
  });

  it("refuses to answer in a shallow checkout", () => {
    // Another branch's tip puts `older` in the clone, outside the cut-off
    // history of `newer`.
    git(repository, "branch", "--quiet", "earlier", older);
    const shallow = path.join(root, "shallow");
    git(root, "clone", "--quiet", "--depth=1", "--no-single-branch", `file://${repository}`, shallow);
    git(shallow, "cat-file", "-e", `${older}^{commit}`);
    expect(() => read(newer, shallow).contains(older)).toThrow("a shallow checkout can't tell");
    expect(() => read(newer, shallow).contains("0".repeat(40))).toThrow("a shallow checkout can't tell");
  });

  it("refuses a source whose manifest it can't read", () => {
    git(repository, "rm", "--quiet", "cli/lib/control-plane-build-identity.json");
    git(repository, "-c", "commit.gpgsign=false", "commit", "--quiet", "-m", "no manifest");
    expect(() => read(git(repository, "rev-parse", "HEAD")).advertisedCapabilities()).toThrow(
      "cli/lib/control-plane-build-identity.json is unreadable",
    );
  });
});
