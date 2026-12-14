import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import {
  PRE_0_2_94_READER_CAPABILITIES,
  previousReleaseSource,
  releaseCompatibilityNotes,
  releaseSource,
} from "./lib/release-notes.mjs";

const CAPABILITIES_NOTE =
  "An agent session or app older than 0.2.94 stops reaching this backend until it is restarted or updated.";
const CATALOG_NOTE =
  "An agent session or app older than 0.2.94 on a computer with many backend profiles stops reading them until it is restarted or updated.";

/** A source as the notes read it: whether it has #1812's catalog writer, and
 * how many capabilities it advertises. */
const source = ({ catalogWriter = false, capabilities = 126 } = {}) => ({
  contains: () => catalogWriter,
  advertisedCapabilities: () => capabilities,
});

describe("release compatibility notes", () => {
  it("says the catalog note first in the release that has #1812's writer", () => {
    expect(releaseCompatibilityNotes(source({ catalogWriter: true }), source())).toEqual([CATALOG_NOTE]);
    expect(releaseCompatibilityNotes(source({ catalogWriter: true }), source({ catalogWriter: true }))).toEqual([]);
    expect(releaseCompatibilityNotes(source(), source())).toEqual([]);
  });

  it("says the capability note first in the release that advertises more than readers before 0.2.94 accept", () => {
    const limit = PRE_0_2_94_READER_CAPABILITIES;
    const at = (capabilities) => source({ catalogWriter: true, capabilities });
    expect(releaseCompatibilityNotes(at(limit + 1), at(limit))).toEqual([CAPABILITIES_NOTE]);
    expect(releaseCompatibilityNotes(at(limit + 2), at(limit + 1))).toEqual([]);
    expect(releaseCompatibilityNotes(at(limit), at(limit - 1))).toEqual([]);
  });

  it("says every note that applies when there is no published release to compare with", () => {
    const current = source({ catalogWriter: true, capabilities: PRE_0_2_94_READER_CAPABILITIES + 1 });
    expect(releaseCompatibilityNotes(current, null)).toEqual([CATALOG_NOTE, CAPABILITIES_NOTE]);
    expect(releaseCompatibilityNotes(source(), null)).toEqual([]);
  });
});

describe("a release source read from git", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-notes-"));
  afterAll(() => fs.rmSync(root, { recursive: true, force: true }));
  const env = withoutLocalGitOverrides();
  const git = (...argv) =>
    execFileSync("git", argv, { cwd: root, env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
  const commit = (capabilities) => {
    const manifest = path.join(root, "cli/lib/control-plane-build-identity.json");
    fs.mkdirSync(path.dirname(manifest), { recursive: true });
    const names = Array.from({ length: capabilities }, (_, index) => `test.c${index}.v1`);
    fs.writeFileSync(manifest, JSON.stringify({ identity: { capabilities: names } }));
    git("add", ".");
    git("-c", "commit.gpgsign=false", "commit", "--quiet", "-m", `${capabilities} capabilities`);
    return git("rev-parse", "HEAD");
  };
  git("init", "--quiet", "--initial-branch=main");
  git("config", "core.hooksPath", "/dev/null");
  git("config", "user.name", "Release notes test");
  git("config", "user.email", "release-notes@example.test");
  const older = commit(PRE_0_2_94_READER_CAPABILITIES);
  const newer = commit(PRE_0_2_94_READER_CAPABILITIES + 1);
  const read = (sha) => releaseSource(sha, { cwd: root, env });

  it("counts the capabilities its control-plane manifest lists", () => {
    expect(read(older).advertisedCapabilities()).toBe(PRE_0_2_94_READER_CAPABILITIES);
    expect(read(newer).advertisedCapabilities()).toBe(PRE_0_2_94_READER_CAPABILITIES + 1);
    expect(releaseCompatibilityNotes(read(newer), read(older))).toEqual([CAPABILITIES_NOTE]);
  });

  it("contains the commits in its history and no commit this checkout lacks", () => {
    expect(read(newer).contains(older)).toBe(true);
    expect(read(older).contains(newer)).toBe(false);
    expect(read(newer).contains("0".repeat(40))).toBe(false);
  });

  const tagListing = "repos/hebbianai/dure/git/matching-refs/tags/v";
  const tags = (...versions) => versions.map((version) => ({ ref: `refs/tags/v${version}` }));
  const released = (version, sourceSha, { draft = false } = {}) => ({
    tag_name: `v${version}`,
    draft,
    body: `<!-- dure-release-v2 ${JSON.stringify({
      runId: "4100",
      sourceRef: "main",
      sourceSha,
      tagSha: "c".repeat(40),
      verification: "full",
      workflowSha: sourceSha,
    })} -->`,
  });
  const previous = (tag, routes) => {
    const reads = [];
    const value = previousReleaseSource({
      tag,
      read: (route) => {
        reads.push(route);
        return routes[route] ?? null;
      },
      cwd: root,
      env,
    });
    return { value, reads };
  };

  it("compares with the newest published release before the tag", () => {
    const { value, reads } = previous("v0.2.31", {
      [tagListing]: tags("0.2.32", "0.2.31", "0.2.30", "0.2.29", "0.2.28", "0.2.27"),
      // v0.2.30 was reserved and never published; v0.2.29 is still a draft.
      "repos/hebbianai/dure/releases/tags/v0.2.29": released("0.2.29", newer, { draft: true }),
      "repos/hebbianai/dure/releases/tags/v0.2.28": released("0.2.28", older),
    });
    expect(value.advertisedCapabilities()).toBe(PRE_0_2_94_READER_CAPABILITIES);
    expect(reads.filter((route) => route !== tagListing)).toEqual([
      "repos/hebbianai/dure/releases/tags/v0.2.30",
      "repos/hebbianai/dure/releases/tags/v0.2.29",
      "repos/hebbianai/dure/releases/tags/v0.2.28",
    ]);
  });

  it("has nothing to compare with when no published release names its source", () => {
    expect(previous("v0.2.31", { [tagListing]: [] }).value).toBeNull();
    expect(previous("v0.2.31", { [tagListing]: tags("0.2.30") }).value).toBeNull();
    const unnamed = { ...released("0.2.30", older), body: "Dure v0.2.30" };
    expect(
      previous("v0.2.31", { [tagListing]: tags("0.2.30"), "repos/hebbianai/dure/releases/tags/v0.2.30": unnamed }).value,
    ).toBeNull();
    // Only so many unpublished tags are tried.
    const many = Array.from({ length: 12 }, (_, index) => `0.2.${index + 1}`);
    const { value, reads } = previous("v0.2.31", {
      [tagListing]: tags(...many),
      "repos/hebbianai/dure/releases/tags/v0.2.1": released("0.2.1", older),
    });
    expect(value).toBeNull();
    expect(reads).toHaveLength(11);
    expect(() => previous("v0.2.31", {})).toThrow("release_tag_listing_invalid");
  });

  it("refuses a source whose manifest it can't read", () => {
    git("rm", "--quiet", "cli/lib/control-plane-build-identity.json");
    git("-c", "commit.gpgsign=false", "commit", "--quiet", "-m", "no manifest");
    expect(() => read(git("rev-parse", "HEAD")).advertisedCapabilities()).toThrow(
      "cli/lib/control-plane-build-identity.json is unreadable",
    );
  });
});
