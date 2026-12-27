// `dure backend releases`: the Dure releases installed on this computer, why
// each one stays, and the removal of the unused ones. `dure backend install`
// and `update` run the removal on the host and report it in the same words, and
// the app runs it on its own computer after it starts.

import { join } from "node:path";
import { BACKEND_COMMANDS } from "./backend-commands-help.mjs";
import { commandUsage } from "./command-help.mjs";
import {
  InstalledReleasesError,
  installedReleaseStore,
  listInstalledReleases,
  removeUnusedReleases,
} from "./installed-releases.mjs";
import { replaceOwnerStateFile } from "./local-backend.mjs";
import { refreshApprovedIntegrations } from "./orchestration-integration-dependency.mjs";
import { readOwnerFile } from "./owner-file-read.mjs";
import { ReleaseUseUnknownError } from "./release-uses.mjs";
import { installedRelease } from "./runtime-diagnostics.mjs";
import { refreshSkills } from "./skill-install.mjs";
import { formatBytes } from "./storage-command.mjs";

const API_VERSION = "dure.releases/v1";
const PROVIDERS = Object.freeze({ claude: "Claude", codex: "Codex" });
/** Where each removal is noted, and each release that went back, in
 * `<DURE_HOME>/backend/logs` beside the backend's own log: nobody sees what the
 * app's cleanup prints. */
const REMOVED_LOG = "removed-releases.log";
const MAX_REMOVED_LOG_LINES = 500;
const MAX_REMOVED_LOG_BYTES = 1024 * 1024;

/** What a use says to a person, by how many things name the release. */
const USES = Object.freeze({
  current: () => "the installed release",
  command: () => "a command in ~/.local/bin",
  backend_record: () => "the backend's records",
  install_backup: () => "an install that can still be undone",
  published_file: () => "a hook Dure published",
  provider_settings: () => "Claude's or Codex's settings",
  own_settings: () => "your own entries in Claude's or Codex's settings",
  project_settings: () => "a project's settings",
  process: (count) => `${count} running process${count === 1 ? "" : "es"}`,
  session: () => "a session",
});

const usesText = (uses) =>
  uses.map(({ use, by }) => (Object.hasOwn(USES, use) ? USES[use](by.length) : use)).join(", ");
const sizeText = (bytes) => (bytes === null ? "size unknown" : formatBytes(bytes));
const totalSize = (releases) => formatBytes(releases.reduce((sum, { bytes }) => sum + (bytes ?? 0), 0));
const count = (number, noun) => `${number} ${noun}${number === 1 ? "" : "s"}`;

/** Why a provider's integration was not moved to this release. */
const NOT_MOVED = Object.freeze({
  needs_approval: () => "stays on its older release: it was changed, or this release asks for more. To approve this one",
  unreadable: () => "could not be read. To set it up again",
  failed: (reason) => `could not be moved to this release (${reason}). To try again`,
});

/** The lines that say what a cleanup did. `there` is for one that ran on
 * another computer. */
export function releaseCleanupLines(cleanup, { there = false } = {}) {
  const at = there ? " there" : "";
  const lines = [];
  for (const { provider, state, reason, command } of cleanup.integrations) {
    if (!Object.hasOwn(NOT_MOVED, state)) continue;
    lines.push(`${PROVIDERS[provider] ?? provider}'s Dure integration${at} ${NOT_MOVED[state](reason)}: ${command}`);
  }
  if (cleanup.incomplete) {
    return [...lines, `The cleanup of older Dure releases${at} did not finish: ${cleanup.incomplete}`];
  }
  if (cleanup.unknown !== null) lines.push(`No older Dure release was removed${at}: ${cleanup.unknown}`);
  if (cleanup.removed.length > 0) {
    lines.push(
      `Removed ${count(cleanup.removed.length, "older Dure release")}${at}, ${totalSize(cleanup.removed)}: ` +
        cleanup.removed.map(({ version }) => version).join(", "),
    );
  }
  // The report of a server has none of these (installed-releases.mjs, ASIDE_MS).
  const waiting = cleanup.waiting ?? [];
  if (waiting.length > 0) {
    lines.push(
      `Set aside ${count(waiting.length, "older Dure release")}${at} that nothing uses, ${totalSize(waiting)}: ` +
        `${waiting.map(({ version }) => version).join(", ")}. A later cleanup deletes what is still unused then.`,
    );
  }
  for (const { version, uses } of cleanup.unknown === null ? cleanup.kept : []) {
    if (!uses.some(({ use }) => use === "current")) lines.push(`Dure ${version} stays${at}, used by ${usesText(uses)}`);
  }
  for (const id of cleanup.changed) lines.push(`${id} stays${at}: its files changed since Dure installed it`);
  for (const name of cleanup.unrecognized) lines.push(`${name} stays${at}: it is not a Dure release of this account`);
  for (const { id, path, reason } of cleanup.misplaced) {
    const why = reason === null ? "" : ` and could not go back (${reason})`;
    lines.push(`${id} is out of its place${at}${why}: ${path}. It is not deleted while anything uses it.`);
  }
  for (const { id, path, reason } of cleanup.unfinished) {
    lines.push(`${id} is not deleted yet${at} (${reason}): ${path}. The next cleanup tries again.`);
  }
  return lines;
}

/** Why a release is there, or that a cleanup would take it. */
const listedText = ({ uses, changed }) =>
  uses.length > 0 ? usesText(uses) : changed ? "unused, and kept: its files changed since Dure installed it" : "unused";

function formatList({ installRoot, releases, waiting, unrecognized, leftovers }) {
  const all = [...releases, ...waiting, ...leftovers];
  const removable = [...releases, ...leftovers].some(({ uses, changed = false }) => uses.length === 0 && !changed);
  const width = Math.max(0, ...all.map(({ id }) => id.length));
  const line = (id, bytes, text) => `  ${id.padEnd(width)}  ${sizeText(bytes).padStart(9)}  ${text}`;
  return [
    `${count(releases.length, "Dure release")} in ${installRoot}, ${totalSize(all)}`,
    ...releases.map((release) => line(release.id, release.bytes, listedText(release))),
    ...waiting.map(({ id, bytes, uses }) =>
      line(id, bytes, uses.length > 0
        ? `set aside, but used by ${usesText(uses)}: the next cleanup puts it back`
        : "set aside as unused, a later cleanup deletes it")),
    ...leftovers.map(({ id, bytes, uses }) =>
      line(id, bytes, `left by a cleanup that was cut short${uses.length > 0 ? `, and used by ${usesText(uses)}` : ""}`)),
    ...unrecognized.map((name) => `  ${name.padEnd(width)}  not a Dure release of this account`),
    ...(removable ? ["Remove what is unused: dure backend releases prune --yes"] : []),
  ].join("\n");
}

const listReport = (store) => ({
  schemaVersion: 1,
  apiVersion: API_VERSION,
  kind: "dure.releases",
  ...listInstalledReleases(store),
});

const spanText = (ms) => (ms < 60_000 ? `${Math.round(ms / 1000)} s` : `${Math.round(ms / 60_000)} min`);

/** What the log says of one release: that it is gone, and the room that made,
 * or that it went back, how long after the move and for what. */
function noteText({ version, bytes, leftover, backAfterMs, uses }) {
  if (backAfterMs !== undefined) {
    return `Put back Dure ${version} after ${spanText(backAfterMs)}, used by ${usesText(uses)}`;
  }
  return `Removed ${leftover ? `what was left of Dure ${version}` : `Dure ${version}`}, ${sizeText(bytes)}`;
}

/** Note what happened to one release. A note that cannot be written is left
 * out, as where no backend has made the folder. */
function noteRelease(dureHome, release) {
  const path = join(dureHome, "backend", "logs", REMOVED_LOG);
  try {
    const source = readOwnerFile(path, MAX_REMOVED_LOG_BYTES);
    const lines = (source ?? "").split("\n").filter(Boolean).slice(1 - MAX_REMOVED_LOG_LINES);
    const note = `${new Date().toISOString()} ${noteText(release)}`;
    replaceOwnerStateFile(path, `${[...lines, note].join("\n")}\n`, source);
  } catch {
    // The command's own answer still says it.
  }
}

/** Move the approved integrations to this release, so that their settings no
 * longer name an older one, and the skills Dure installed with them, then
 * remove what nothing uses. */
function cleanupReport(store, { cliScriptPath, channel }) {
  const { homeDirectory } = store;
  const integrations = refreshApprovedIntegrations({
    cliScriptPath,
    channel,
    homeDirectory,
    dureHome: store.dureHomes[0],
  });
  try {
    refreshSkills({ home: homeDirectory, release: installedRelease(cliScriptPath) });
  } catch {
    // `dure doctor` still names a skill that stayed behind.
  }
  return {
    schemaVersion: 1,
    apiVersion: API_VERSION,
    kind: "dure.releases.cleanup",
    integrations,
    ...removeUnusedReleases(store, { note: (release) => noteRelease(store.dureHomes[0], release) }),
  };
}

const formatCleanup = (cleanup) => releaseCleanupLines(cleanup).join("\n") || "No unused Dure releases.";

function errorReport(error) {
  return {
    schemaVersion: 1,
    apiVersion: API_VERSION,
    kind: "dure.releases.error",
    error: { code: error.code, message: error.message },
  };
}

/** Exit 0 when it did what was asked, 1 when a cleanup left something it
 * should have removed, 2 when it could not look. */
export function runBackendReleasesCommand(opts, { cliScriptPath, channel, fail, platform }) {
  const [, action, ...rest] = opts.rest;
  const prune = action === "prune";
  if ((action !== undefined && !prune) || rest.length > 0 || opts.backendSpecified || (opts.yes && !prune)) {
    fail(`Usage: ${commandUsage(BACKEND_COMMANDS, "releases")}`);
  }
  let report;
  try {
    const store = installedReleaseStore({ cliScriptPath, platform });
    // Without --yes a prune only shows what it would remove.
    report = prune && opts.yes ? cleanupReport(store, { cliScriptPath, channel }) : listReport(store);
  } catch (error) {
    if (!(error instanceof InstalledReleasesError || error instanceof ReleaseUseUnknownError)) throw error;
    if (opts.json) process.stdout.write(`${JSON.stringify(errorReport(error))}\n`);
    else process.stderr.write(`${error.message}\n`);
    return 2;
  }
  const cleanup = report.kind === "dure.releases.cleanup";
  process.stdout.write(`${opts.json ? JSON.stringify(report) : cleanup ? formatCleanup(report) : formatList(report)}\n`);
  return cleanup && (report.unknown !== null || report.misplaced.length + report.unfinished.length > 0) ? 1 : 0;
}
