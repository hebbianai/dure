// The notes a public release's draft is created with.
//
// Besides what was built and how it was checked, a release says once what
// people who still run an older Dure lose when they meet it (#1813). A
// compatibility note's `appliesTo` reads the release's source. A release says
// the note when its source shows the change and no published release's notes
// have said it yet: the first release that breaks an older reader says so, and
// if that release went out without it, the next one does. What an older
// reader can't read, and the words for it, live in cli/lib/older-readers.mjs,
// which `dure doctor` shares; a change that makes a release unreadable for an
// older reader adds its note here.
import { spawnSync } from "node:child_process";
import { OLDER_READER_LIMITS, OLDER_READER_NOTICES } from "../../cli/lib/older-readers.mjs";
import { RELEASE_REPOSITORY, listReleases } from "./public-release-contract.mjs";
import { compareVersions, isReleaseTag } from "./release-version.mjs";
import { collectWhatsNew, releasePageLines } from "./whats-new.mjs";

const BUILD_IDENTITY_PATH = "cli/lib/control-plane-build-identity.json";

// #1812: `dure profiles add` may write a profile catalog of up to 1 MiB.
const PROFILE_CATALOG_WRITER_1_MIB = "2982c9d4f1b78e8c5eac5bd540148b1415fa14b1";
// #3216: the CLI installs without group or other write access and reinstalling repairs an older install.
const CLI_INSTALL_MODES = "b3b6c5216551f22d0db75b83999a5c77bacbe483";
// #3263: older backends cannot read a Runs page containing a Cloud agent.
const CLOUD_AGENT_WRITER = "0423eb880e9795323eeb5c1b6d328b854c123f60";
// #3634: a message's lines call a file that is no picture a file; a reader
// from before #3910 knows only the earlier word and takes none of the lines.
// The newest phone build without #3910 is 0.2.1 build 19.
const ATTACHED_FILE_LINE_WRITER = "723ae430d91fdbb34e0ea04ef8579d2954a7a4d8";
// #3700: Chat's Claude Code 2.1.353 asks before read-only commands with shell syntax.
const CHAT_SHELL_SYNTAX_APPROVALS = "7bf815aacc78be2577aeca5456e2bf69b0b75faa";
// #4288: an agent takes up to 120 messages an hour from a remote backend, and
// those that wait for the pace are never dropped.
const REMOTE_MESSAGES_120_AN_HOUR = "245c4dc2a2a1d49b7db2e46d651b081aac2355f3";
// #4811: Chat's Claude Code 2.1.358 runs Opus 5.6 and Sonnet 5.6 for the provider's
// model names, at medium effort when none is picked.
const CHAT_MODELS_5_6 = "abd86a060c5ae3d26d323e39aa8209211cc70e41";
// #5536: Hmux Hosts leave four implied names out of their manifests.
const SHORTER_HOST_MANIFEST = "5335e7175ea94cb563f5a2ab9bf98db582e82c90";

const COMPATIBILITY_NOTES = Object.freeze([
  {
    appliesTo: (source) => source.contains(PROFILE_CATALOG_WRITER_1_MIB),
    text: OLDER_READER_NOTICES.profileCatalog,
  },
  {
    appliesTo: (source) => source.advertisedCapabilities() > OLDER_READER_LIMITS.capabilities,
    text: OLDER_READER_NOTICES.capabilities,
  },
  {
    appliesTo: (source) => source.contains(CLI_INSTALL_MODES),
    text: "The CLI is installed without group or other write access; run `dure install --global` to repair an existing install.",
  },
  {
    appliesTo: (source) => source.contains(CLOUD_AGENT_WRITER),
    text: "After you create a Cloud agent, don't go back to 0.3.4 or older.",
  },
  {
    appliesTo: (source) => source.contains(ATTACHED_FILE_LINE_WRITER),
    text: "On a computer with an older Dure, and in the phone app 0.2.1 (build 19) or older, a message with a file that is not a picture shows its files as text, without thumbnails.",
  },
  {
    appliesTo: (source) => source.contains(CHAT_SHELL_SYNTAX_APPROVALS),
    text: "Claude Chat now asks for approval before some read-only shell commands that use shell syntax, such as `echo $HOME`; this comes from the Claude runtime.",
  },
  {
    appliesTo: (source) => source.contains(REMOTE_MESSAGES_120_AN_HOUR),
    text: "Each of your agents now takes up to 120 messages an hour from a remote backend instead of 30, and messages past that wait instead of being lost.",
  },
  {
    appliesTo: (source) => source.contains(CHAT_MODELS_5_6),
    text: "In Claude Chat, Default and Opus now run Opus 5.6 and Sonnet runs Sonnet 5.6 (both were 5.5); an agent set to an exact model stays on it. With no effort picked they start at medium, and an effort saved in Claude Code for 5.5 doesn't carry over. This comes from the Claude runtime.",
  },
  {
    appliesTo: (source) => source.contains(SHORTER_HOST_MANIFEST),
    text: "On a shared server, Dure before 0.2.131 may refuse to stop an idle agent or leave an interrupted start pending. Before 0.2.130 it can also miss a status update. Update and restart older copies.",
  },
]);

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
      const shallow = git("rev-parse", "--is-shallow-repository");
      if (shallow.status !== 0 || shallow.stdout.trim() !== "false")
        return fail(shallow, `a shallow checkout can't tell whether it has ${commit}`);
      if (git("cat-file", "-e", `${commit}^{commit}`).status !== 0) return false;
      const result = git("merge-base", "--is-ancestor", commit, sha);
      if (result.status === 0 || result.status === 1) return result.status === 0;
      return fail(result, "git merge-base failed");
    },
    /** How many capabilities the source's control plane advertises on the
     * platform whose build lists the most: the shared list and that
     * platform's own names. */
    advertisedCapabilities() {
      const result = git("show", `${sha}:${BUILD_IDENTITY_PATH}`);
      if (result.status !== 0) return fail(result, `${BUILD_IDENTITY_PATH} is unreadable`);
      const identity = JSON.parse(result.stdout)?.identity;
      const capabilities = identity?.capabilities;
      if (!Array.isArray(capabilities)) return fail(result, `${BUILD_IDENTITY_PATH} lists no capabilities`);
      const added = Object.values(identity.platformCapabilities ?? {});
      if (!added.every(Array.isArray)) return fail(result, `${BUILD_IDENTITY_PATH} lists invalid platform capabilities`);
      return capabilities.length + Math.max(0, ...added.map((names) => names.length));
    },
  };
}

/** Every published release's tag and notes; a draft's notes no one has read.
 * `read(route)` answers a GitHub API route. */
export function publishedReleases(read) {
  return listReleases(read)
    .filter((entry) => entry?.draft === false)
    .map((entry) => ({ tag: String(entry.tag_name ?? ""), notes: String(entry.body ?? "") }));
}

/** The changes since the last version published before this one, also those of
 * a version between them that stayed a draft. */
function changesToPublish({ version, sourceSha, published, env }) {
  const earlier = published
    .filter(({ tag }) => isReleaseTag(tag) && compareVersions(tag.slice(1), version) < 0)
    .map(({ tag }) => tag.slice(1))
    .sort(compareVersions);
  const last = earlier.at(-1);
  return collectWhatsNew({ env, head: sourceSha, version }).filter((entry) =>
    last ? compareVersions(entry.version, last) > 0 : entry.version === version,
  );
}

/** The notes `tag`'s draft is created with, from the release's checkout in the
 * current directory. */
export function draftReleaseNotes({ tag, tagSha, sourceSha, proof, verification, linux, read, env }) {
  const notice =
    verification === "full"
      ? "Full release regression completed."
      : "Beta: this version had the short check every Beta version gets: the repository checks of its commit, signing, notarization and the packaged start. The full regression comes before a version reaches Stable, and no full-suite success is claimed for this one.";
  const platforms = linux
    ? "macOS Apple Silicon and Linux (x86_64, arm64)"
    : "macOS Apple Silicon";
  const signing = linux
    ? "The macOS app is Developer ID signed, notarized and stapled. The Linux AppImage and Debian packages, and the backend archives that dure backend install sends to Linux hosts, carry the same updater signature as the macOS archive; they are not signed by a Linux distribution."
    : "Developer ID signed; the app is notarized and stapled.";
  const published = publishedReleases(read);
  const compatibility = releaseCompatibilityNotes(releaseSource(sourceSha, { env }), published.map(({ notes }) => notes))
    .map((note) => `- ${note}\n`)
    .join("");
  const whatsNew = releasePageLines(changesToPublish({ version: tag.slice(1), sourceSha, published, env }));
  return `Dure ${tag} Public Beta for ${platforms}.\n\n${signing} Installation and restart require your explicit action.\n\n${whatsNew && `What's new:\n${whatsNew}\n`}${compatibility && `Compatibility:\n${compatibility}\n`}${notice}\n\nCorresponding source: https://github.com/${RELEASE_REPOSITORY}/tree/${tagSha}\nBuild: https://github.com/${RELEASE_REPOSITORY}/actions/runs/${proof.runId}\nProtected workflow: https://github.com/${RELEASE_REPOSITORY}/tree/${proof.workflowSha}\n\n<!-- dure-release-v2 ${JSON.stringify(proof)} -->`;
}
