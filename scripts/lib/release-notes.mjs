// The notes a public release's draft is created with.
//
// Besides what was built and how it was checked, a release says once what
// people who still run an older Dure lose when they meet it (#1813). A
// compatibility note's `appliesTo` reads the release's source. A release says
// the note when its source shows the change and no published release's notes
// have said it yet: the first release that breaks an older reader says so, and
// if that release went out without it, the next one does. A change that makes
// a release unreadable for an older reader adds its note here.
import { spawnSync } from "node:child_process";
import { RELEASE_REPOSITORY } from "./public-release-contract.mjs";

const BUILD_IDENTITY_PATH = "cli/lib/control-plane-build-identity.json";

/** The most capabilities a reader older than 0.2.94 accepts. Since 0.2.94
 * readers accept cli/lib/backend-capability-accept-limit.json. */
export const PRE_0_2_94_READER_CAPABILITIES = 128;

// #1812: `dure profiles add` may write a profile catalog of up to 1 MiB, and
// readers older than 0.2.94 refuse a whole catalog over 64 KiB.
const PROFILE_CATALOG_WRITER_1_MIB = "2982c9d4f1b78e8c5eac5bd540148b1415fa14b1";

const COMPATIBILITY_NOTES = Object.freeze([
  {
    appliesTo: (source) => source.contains(PROFILE_CATALOG_WRITER_1_MIB),
    text:
      "An agent session or app older than 0.2.94 on a computer with many backend " +
      "profiles stops reading them until it is restarted or updated.",
  },
  {
    appliesTo: (source) => source.advertisedCapabilities() > PRE_0_2_94_READER_CAPABILITIES,
    text:
      "An agent session or app older than 0.2.94 stops reaching this backend " +
      "until it is restarted or updated.",
  },
]);

const RELEASES_PER_PAGE = 100;
const RELEASE_PAGES = 100;

/** The compatibility notes a release of `source` says: those that apply to it
 * and that none of `publishedNotes`, the notes of the releases already
 * published, says. */
export function releaseCompatibilityNotes(source, publishedNotes) {
  return COMPATIBILITY_NOTES.filter(
    (note) => note.appliesTo(source) && !publishedNotes.some((notes) => notes.includes(note.text)),
  ).map((note) => note.text);
}

/** The release source at commit `sha`, read with git in `cwd`, a checkout that
 * holds main's whole history. */
export function releaseSource(sha, { cwd, env = process.env } = {}) {
  const git = (...argv) => spawnSync("git", argv, { cwd, env, encoding: "utf8" });
  const fail = (result, what) => {
    throw new Error(`release source ${sha}: ${what}: ${(result.stderr || "").trim()}`);
  };
  return {
    /** Whether the source has `commit` in its history. A full clone holds every
     * commit of main, so a commit it lacks is in no main source; a shallow one
     * can't tell. */
    contains(commit) {
      if (git("cat-file", "-e", `${commit}^{commit}`).status !== 0) {
        const shallow = git("rev-parse", "--is-shallow-repository");
        if (shallow.status !== 0 || shallow.stdout.trim() !== "false")
          return fail(shallow, `a shallow checkout can't tell whether it has ${commit}`);
        return false;
      }
      const result = git("merge-base", "--is-ancestor", commit, sha);
      if (result.status === 0 || result.status === 1) return result.status === 0;
      return fail(result, "git merge-base failed");
    },
    /** How many capabilities the source's control plane advertises. */
    advertisedCapabilities() {
      const result = git("show", `${sha}:${BUILD_IDENTITY_PATH}`);
      if (result.status !== 0) return fail(result, `${BUILD_IDENTITY_PATH} is unreadable`);
      const capabilities = JSON.parse(result.stdout)?.identity?.capabilities;
      if (!Array.isArray(capabilities)) return fail(result, `${BUILD_IDENTITY_PATH} lists no capabilities`);
      return capabilities.length;
    },
  };
}

/** The notes of every published release. `read(route)` answers a GitHub API
 * route; the authenticated listing also returns drafts, which no one has read. */
export function publishedReleaseNotes(read) {
  const notes = [];
  for (let page = 1; page <= RELEASE_PAGES; page++) {
    const entries = read(`repos/${RELEASE_REPOSITORY}/releases?per_page=${RELEASES_PER_PAGE}&page=${page}`);
    if (!Array.isArray(entries)) throw new Error("release_listing_invalid");
    for (const entry of entries) if (entry?.draft === false) notes.push(String(entry.body ?? ""));
    if (entries.length < RELEASES_PER_PAGE) return notes;
  }
  throw new Error("release_listing_incomplete");
}

/** The notes `tag`'s draft is created with, from the release's checkout in the
 * current directory. */
export function draftReleaseNotes({ tag, tagSha, sourceSha, proof, verification, linux, read, env }) {
  const notice =
    verification === "full"
      ? "Full release regression completed."
      : "Full regression is DEFERRED for this emergency 0.2.x beta; no full-suite success is claimed. Focused and packaged checks do not certify every provider, platform or previously reported incident.";
  const platforms = linux
    ? "macOS Apple Silicon and Linux (x86_64, arm64)"
    : "macOS Apple Silicon";
  const signing = linux
    ? "The macOS app is Developer ID signed, notarized and stapled. The Linux AppImage and Debian packages carry the same updater signature as the macOS archive; they are not signed by a Linux distribution."
    : "Developer ID signed; the app is notarized and stapled.";
  const compatibility = releaseCompatibilityNotes(releaseSource(sourceSha, { env }), publishedReleaseNotes(read))
    .map((note) => `- ${note}\n`)
    .join("");
  return `Dure ${tag} Public Beta for ${platforms}.\n\nBasic and Beta interfaces. ${signing} Installation and restart require your explicit action.\n\n${compatibility && `Compatibility:\n${compatibility}\n`}${notice}\n\nCorresponding source: https://github.com/${RELEASE_REPOSITORY}/tree/${tagSha}\nBuild: https://github.com/${RELEASE_REPOSITORY}/actions/runs/${proof.runId}\nProtected workflow: https://github.com/${RELEASE_REPOSITORY}/tree/${proof.workflowSha}\n\n<!-- dure-release-v2 ${JSON.stringify(proof)} -->`;
}
