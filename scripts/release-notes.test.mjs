import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import { OLDER_READER_LIMITS } from "../cli/lib/older-readers.mjs";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import {
  publishedReleases,
  releaseCompatibilityNotes,
  releaseSource,
} from "./lib/release-notes.mjs";

const CAPABILITIES_NOTE =
  "An agent session or app older than 0.2.94 stops reaching this backend until it is restarted or updated.";
const CATALOG_NOTE =
  "An agent session or app older than 0.2.94 on a computer with many backend profiles stops reading them until it is restarted or updated.";
const CLI_MODES_NOTE =
  "The CLI is installed without group or other write access; run `dure install --global` to repair an existing install.";
const CLOUD_NOTE = "After you create a Cloud agent, don't go back to 0.3.4 or older.";
const FILE_LINES_NOTE =
  "On a computer with an older Dure, and in the phone app 0.2.1 (build 19) or older, a message with a file that is not a picture shows its files as text, without thumbnails.";
const CHAT_APPROVALS_NOTE =
  "Claude Chat now asks for approval before some read-only shell commands that use shell syntax, such as `echo $HOME`; this comes from the Claude runtime.";
const REMOTE_MESSAGES_NOTE =
  "Each of your agents now takes up to 120 messages an hour from a remote backend instead of 30, and messages past that wait instead of being lost.";
const CHAT_MODELS_NOTE =
  "In Claude Chat, Default and Opus now run Opus 5.6 and Sonnet runs Sonnet 5.6 (both were 5.5); an agent set to an exact model stays on it. With no effort picked they start at medium, and an effort saved in Claude Code for 5.5 doesn't carry over. This comes from the Claude runtime.";
const HOST_NOTE =
  "On a shared server, Dure before 0.2.131 may refuse to stop an idle agent or leave an interrupted start pending. Before 0.2.130 it can also miss a status update. Update and restart older copies.";
// The commits that first ship each change.
const CATALOG_WRITER = "2982c9d4f1b78e8c5eac5bd540148b1415fa14b1";
const CLI_MODES = "b3b6c5216551f22d0db75b83999a5c77bacbe483";
const CLOUD_WRITER = "0423eb880e9795323eeb5c1b6d328b854c123f60";
const FILE_LINE_WRITER = "723ae430d91fdbb34e0ea04ef8579d2954a7a4d8";
const CHAT_APPROVALS = "7bf815aacc78be2577aeca5456e2bf69b0b75faa";
const REMOTE_MESSAGES = "245c4dc2a2a1d49b7db2e46d651b081aac2355f3";
const CHAT_MODELS = "abd86a060c5ae3d26d323e39aa8209211cc70e41";
const SHORTER_HOST_MANIFEST = "5335e7175ea94cb563f5a2ab9bf98db582e82c90";

/** A source as the notes read it: the commits it has, and how many
 * capabilities it advertises. */
const source = ({ has = [], capabilities = 126 } = {}) => ({
  contains: (commit) => has.includes(commit),
  advertisedCapabilities: () => capabilities,
});
/** Notes a release was published with, as an operator may have edited them. */
const said = (...notes) => `Dure v0.2.122 Public Beta.\n\nCompatibility:\n${notes.map((note) => `- ${note}\n`).join("")}`;

describe("release compatibility notes", () => {
  it("says the catalog note until a published release has said it", () => {
    expect(releaseCompatibilityNotes(source({ has: [CATALOG_WRITER] }), [said()])).toEqual([CATALOG_NOTE]);
    expect(releaseCompatibilityNotes(source({ has: [CATALOG_WRITER] }), [said(), said(CATALOG_NOTE)])).toEqual([]);
    expect(releaseCompatibilityNotes(source(), [])).toEqual([]);
  });

  it("says the CLI install modes note once, from the first release whose source installs that way", () => {
    const published = [said(CATALOG_NOTE)];
    const current = source({ has: [CATALOG_WRITER, CLI_MODES] });
    expect(releaseCompatibilityNotes(source({ has: [CATALOG_WRITER] }), published)).toEqual([]);
    expect(releaseCompatibilityNotes(current, published)).toEqual([CLI_MODES_NOTE]);
    expect(releaseCompatibilityNotes(current, [...published, said(CLI_MODES_NOTE)])).toEqual([]);
  });

  it("warns once when a release can create Cloud agents, starting with the writer", () => {
    const reader = "d060f192107a08e3256f6d8c961b78c9df2010c1";
    const writer = source({ has: [reader, CLOUD_WRITER] });
    expect(releaseCompatibilityNotes(source({ has: [reader] }), [])).toEqual([]);
    expect(releaseCompatibilityNotes(writer, [said()])).toEqual([CLOUD_NOTE]);
    expect(releaseCompatibilityNotes(writer, [said(CLOUD_NOTE)])).toEqual([]);
  });

  it("says once what an older phone or computer shows of a message with a file that is no picture (#3634)", () => {
    // The readers that take both words (#3910) break nothing; the writer does.
    const reader = "612991390858895b32e1366ca7afd458f906e421";
    const writer = source({ has: [reader, FILE_LINE_WRITER] });
    expect(releaseCompatibilityNotes(source({ has: [reader] }), [])).toEqual([]);
    expect(releaseCompatibilityNotes(writer, [said()])).toEqual([FILE_LINES_NOTE]);
    expect(releaseCompatibilityNotes(writer, [said(FILE_LINES_NOTE)])).toEqual([]);
  });

  it("says once that Claude Chat asks before more read-only commands (#3700)", () => {
    const current = source({ has: [CHAT_APPROVALS] });
    expect(releaseCompatibilityNotes(source(), [])).toEqual([]);
    expect(releaseCompatibilityNotes(current, [said()])).toEqual([CHAT_APPROVALS_NOTE]);
    expect(releaseCompatibilityNotes(current, [said(CHAT_APPROVALS_NOTE)])).toEqual([]);
  });

  it("says once that agents take more messages from a remote backend and lose none (#4288)", () => {
    const current = source({ has: [REMOTE_MESSAGES] });
    expect(releaseCompatibilityNotes(current, [said()])).toEqual([REMOTE_MESSAGES_NOTE]);
    expect(releaseCompatibilityNotes(current, [said(REMOTE_MESSAGES_NOTE)])).toEqual([]);
  });

  it("says once that Claude Chat's model names run the 5.6 models, at medium effort when none is picked (#4811)", () => {
    const current = source({ has: [CHAT_MODELS] });
    expect(releaseCompatibilityNotes(source(), [])).toEqual([]);
    expect(releaseCompatibilityNotes(current, [said()])).toEqual([CHAT_MODELS_NOTE]);
    expect(releaseCompatibilityNotes(current, [said(CHAT_MODELS_NOTE)])).toEqual([]);
  });

  it("warns once when a shared Host stops listing implied capabilities", () => {
    const current = source({ has: [SHORTER_HOST_MANIFEST] });
    expect(releaseCompatibilityNotes(source(), [])).toEqual([]);
    expect(releaseCompatibilityNotes(current, [])).toEqual([HOST_NOTE]);
    expect(releaseCompatibilityNotes(current, [said(HOST_NOTE)])).toEqual([]);
  });

  it("says the capability note once the source advertises more than readers before 0.2.94 accept", () => {
    const limit = OLDER_READER_LIMITS.capabilities;
    const at = (capabilities) => source({ has: [CATALOG_WRITER], capabilities });
    const published = [said(CATALOG_NOTE)];
    expect(releaseCompatibilityNotes(at(limit), published)).toEqual([]);
    expect(releaseCompatibilityNotes(at(limit + 1), published)).toEqual([CAPABILITIES_NOTE]);
    expect(releaseCompatibilityNotes(at(limit + 2), [...published, said(CAPABILITIES_NOTE)])).toEqual([]);
  });

  it("says every note that applies when no release has said any", () => {
    const current = source({
      has: [
        CATALOG_WRITER,
        CLI_MODES,
        CLOUD_WRITER,
        FILE_LINE_WRITER,
        CHAT_APPROVALS,
        REMOTE_MESSAGES,
        CHAT_MODELS,
        SHORTER_HOST_MANIFEST,
      ],
      capabilities: OLDER_READER_LIMITS.capabilities + 1,
    });
    expect(releaseCompatibilityNotes(current, [])).toEqual([
      CATALOG_NOTE,
      CAPABILITIES_NOTE,
      CLI_MODES_NOTE,
      CLOUD_NOTE,
      FILE_LINES_NOTE,
      CHAT_APPROVALS_NOTE,
      REMOTE_MESSAGES_NOTE,
      CHAT_MODELS_NOTE,
      HOST_NOTE,
    ]);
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
    const notes = publishedReleases((path) => pages[path]).map((release) => release.notes);
    expect(notes).toHaveLength(101);
    expect(notes.slice(0, 1).concat(notes.slice(-2))).toEqual(["one", "two", ""]);
    expect(notes).not.toContain(CATALOG_NOTE);
  });

  it("refuses a listing it can't read", () => {
    expect(() => publishedReleases(() => null)).toThrow("release_listing_invalid");
    const full = Array.from({ length: 100 }, () => entry(false, "x"));
    expect(() => publishedReleases(() => full)).toThrow("release_listing_incomplete");
  });
});

describe("a release source read from git", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-notes-"));
  afterAll(() => fs.rmSync(root, { recursive: true, force: true }));
  const repository = path.join(root, "repository");
  const env = withoutLocalGitOverrides();
  const git = (cwd, ...argv) =>
    execFileSync("git", argv, { cwd, env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
  const commit = (capabilities, platformCapabilities) => {
    const manifest = path.join(repository, "cli/lib/control-plane-build-identity.json");
    fs.mkdirSync(path.dirname(manifest), { recursive: true });
    const names = Array.from({ length: capabilities }, (_, index) => `test.c${index}.v1`);
    fs.writeFileSync(manifest, JSON.stringify({ identity: { capabilities: names, platformCapabilities } }));
    git(repository, "add", ".");
    git(repository, "-c", "commit.gpgsign=false", "commit", "--quiet", "-m", `${capabilities} capabilities`);
    return git(repository, "rev-parse", "HEAD");
  };
  fs.mkdirSync(repository);
  git(repository, "init", "--quiet", "--initial-branch=main");
  git(repository, "config", "core.hooksPath", "/dev/null");
  git(repository, "config", "user.name", "Release notes test");
  git(repository, "config", "user.email", "release-notes@example.test");
  // One platform's own names take its build past the limit.
  const platformed = commit(OLDER_READER_LIMITS.capabilities - 1, {
    linux: ["test.linux.a.v1", "test.linux.b.v1"],
    macos: ["test.macos.v1"],
  });
  const older = commit(OLDER_READER_LIMITS.capabilities);
  const newer = commit(OLDER_READER_LIMITS.capabilities + 1);
  const read = (sha, cwd = repository) => releaseSource(sha, { cwd, env });

  it("counts the capabilities its control-plane manifest lists", () => {
    expect(read(older).advertisedCapabilities()).toBe(OLDER_READER_LIMITS.capabilities);
    expect(read(newer).advertisedCapabilities()).toBe(OLDER_READER_LIMITS.capabilities + 1);
    expect(releaseCompatibilityNotes(read(newer), [])).toContain(CAPABILITIES_NOTE);
  });

  it("counts the platform whose build lists the most", () => {
    expect(read(platformed).advertisedCapabilities()).toBe(OLDER_READER_LIMITS.capabilities + 1);
    expect(releaseCompatibilityNotes(read(platformed), [])).toContain(CAPABILITIES_NOTE);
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
