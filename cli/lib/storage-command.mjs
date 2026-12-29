import { missingOptionValue } from "./option-value.mjs";
import { backendRequestErrorReport } from "./backend-request-failure.mjs";
import { BACKEND_WORKFLOW_DEADLINE_MS, performBackendProfileRequest } from "./backend-transport.mjs";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { projectWords, wholeProjectId } from "./project-selector.mjs";
import { listRunRecords } from "./run-agent-selection.mjs";
import { shortId } from "./short-id.mjs";
import { conversationLines } from "./storage-conversations.mjs";

const STORAGE_CAPABILITY = "storage.v1";
/** The backend takes `timeLimitMs`: it answers by then with what it measured
 * and names the checkouts left over. */
const TIME_LIMIT_CAPABILITY = "storage.time_limit.v1";
/** The backend accepts `partialBuildOutput: true` and keeps checked worktrees
 * whose size walk did not finish in `checkouts` with `buildOutputIncomplete`. */
const PARTIAL_BUILD_OUTPUT_CAPABILITY = "storage.partial_build_output.v1";
const RECLAIM_ONLY_CAPABILITY = "storage.reclaim_only.v1";
/** The backend measures provider conversation sizes and dates (#4898). */
const CONVERSATIONS_CAPABILITY = "storage.conversations.v1";
/** Minimum remaining budget before `dure storage` walks conversations instead
 * of reading the cached snapshot. */
const MIN_CONVERSATIONS_MEASURE_MS = 5_000;
/** Measuring every checkout reads every file of its build output; the backend
 * allows these requests its long response deadline. */
const STORAGE_DEADLINE_MS = 180_000;
/** Kept back from that deadline for the answer: a walk that stops first ends
 * the Git checks it is in. */
const ANSWER_RESERVE_MS = 30_000;
/** A measurement this long says how long it may still take. */
const SLOW_NOTICE_MS = 3_000;
/** A host with hundreds of worktrees answers with more than the default
 * 256 KiB; the backend caps its own responses here too. */
const MAX_RESPONSE_BYTES = 2 * 1024 * 1024;
const LARGEST_ROWS = 10;

const STORAGE_HELP = `dure storage — free space and build output on the backend's host (Beta)

  dure storage [--project PROJECT] [--all] [--backend ID] [--json]
  dure storage reclaim [--project PROJECT] [--yes] [--include-ignored] [--backend ID] [--json]

dure storage shows the free space of the volumes holding the backend's
registered projects, the space used by store migration backups, for each
repository the build output (target folders) of its main checkout and every
linked worktree (largest first), and the space used by agents' conversations
in each provider's folder (reading only file sizes and dates, never contents).
--all lists every worktree. --project measures one project, by its name or ID
(dure projects list shows both). Nothing is measured in the background.

Measuring reads those folders, so it can take minutes on a large host. When the
time runs out, what was measured is shown, a size with ≥ is what was read by
then, and the projects left over are named with the command that measures each.
With --json those checkouts are under "unmeasured".

A worktree in use names the agents that hold it and counts other holders, such as
an open shell. A stopped agent holds its worktree until it is removed; when only
stopped agents hold one, the command that removes them is shown.

A worktree Dure created for a Run is reclaimable when no session uses it, it
has no uncommitted or untracked changes, it holds no non-regenerable ignored
files (such as .env or local output), Git has not locked it, its commits are
on a branch, and no other worktree, clone or registered project lies inside it.
"merged" means everything its branch changed is already on the default branch.
dure storage reclaim lists the reclaimable worktrees, any worktrees kept only
for ignored files (naming them), and the ignored CACHEDIR.TAG build outputs of
merged, unused worktrees and removes nothing; with --yes it removes the clean
worktrees and build outputs (git worktree remove for whole worktrees, or only
the build output folder while keeping code, commits and uncommitted files),
checking each one again first. Add --include-ignored alongside --yes to also
remove worktrees kept only for ignored files after reviewing their names.
Branches and commits are kept, so a worktree can be created again. Worktrees
Dure did not create are never removed whole.

Worktrees are removed one at a time and each result is shown as it comes.
Exit status: 0 done, 1 a removal failed or was cut off, 2 refused before
anything was removed.`;

const HOLD_LABELS = {
  in_use: "in use",
  locked: "locked",
  contains_checkout: "holds another checkout",
  dirty: "uncommitted changes",
  detached_unreachable: "commits on no branch",
  ignored_files: "ignored files",
  unavailable: "could not check",
};

const REASON_LABELS = { merged: "merged", no_session: "no session" };

function usage(message) {
  return new Error(`${message}\n\n${STORAGE_HELP}`);
}

export function parseStorageCommand(args) {
  const action = args[0] === "reclaim" ? "reclaim" : "inspect";
  const list = action === "reclaim" ? args.slice(1) : args;
  const flags = action === "reclaim"
    ? { "--yes": "yes", "--include-ignored": "includeIgnored", "--json": "json" }
    : { "--all": "all", "--json": "json" };
  const options = {};
  for (let index = 0; index < list.length; index += 1) {
    const argument = list[index];
    if (["--help", "-h", "help"].includes(argument)) return { action: "help" };
    if (argument === "--project" || argument === "--backend") {
      const value = list[index + 1];
      if (value === undefined) throw new Error(missingOptionValue(argument));
      if (value.startsWith("--")) {
        throw usage(`${argument} needs a value.`);
      }
      const key = argument.slice(2);
      if (Object.hasOwn(options, key)) throw usage(`${argument} was given twice.`);
      options[key] = value;
      index += 1;
    } else if (Object.hasOwn(flags, argument)) {
      options[flags[argument]] = true;
    } else {
      const command = action === "reclaim" ? "dure storage reclaim" : "dure storage";
      throw usage(
        argument.startsWith("-")
          ? `Unknown option ${argument} for ${command}.`
          : `Unknown argument ${argument} for ${command}.`,
      );
    }
  }
  return { action, ...options };
}

const GIB = 1024 ** 3;
const MIB = 1024 ** 2;

export function formatBytes(bytes) {
  if (bytes >= GIB) return `${(bytes / GIB).toFixed(1)} GiB`;
  if (bytes >= MIB) return `${Math.round(bytes / MIB)} MiB`;
  return `${Math.round(bytes / 1024)} KiB`;
}

/** The worktree's path inside the repository (`.worktrees/name`) when it lies
 * there, otherwise its full path. */
function checkoutLabel(storage, checkout) {
  if (checkout.main) return "(main checkout)";
  const root = storage.repositoryPath.replace(/[\\/]+$/u, "");
  const rest = checkout.path.slice(root.length);
  return checkout.path.startsWith(root) && /^[\\/]./u.test(rest) ? rest.slice(1) : checkout.path;
}

/** Why a worktree stays. One in use says who holds it; one kept for ignored
 * files names them. `heldBy` and `ignoredFiles` are absent when the backend
 * predates them or has none to name. */
function holdLabel({ hold, heldBy, ignoredFiles }) {
  if (hold === "ignored_files" && Array.isArray(ignoredFiles?.entries) && ignoredFiles.entries.length > 0) {
    const listed = ignoredFiles.entries.join(", ");
    return ignoredFiles.more > 0
      ? `ignored files: ${listed} and ${ignoredFiles.more} more`
      : `ignored files: ${listed}`;
  }
  const label = HOLD_LABELS[hold] ?? hold;
  if (!heldBy) return label;
  const names = heldBy.agents.map(({ name, stopped }) => (stopped ? `${name} (stopped)` : name));
  return `${label} by ${[...names, ...(heldBy.more > 0 ? [`${heldBy.more} more`] : [])].join(", ")}`;
}

/** The stopped Agents whose removal frees a worktree that only they hold. */
const releasingAgents = ({ heldBy } = {}) =>
  (!heldBy || heldBy.more > 0 || !heldBy.agents.every(({ stopped }) => stopped) ? [] : heldBy.agents);

/** What frees a worktree that only stopped Agents hold: the command that
 * removes each on this backend by its ID as `holderId` gives it. A name never
 * decides a removal, which is permanent: the app could take it for another
 * Agent. */
function releaseCommands(reclaim, backendId, holderId) {
  return releasingAgents(reclaim).map(({ agentId }) => dureCommandLine(["remove", holderId(agentId), "--backend", backendId]));
}

/** How the hint names each stopped Agent that holds a worktree: by its 8
 * characters where dure remove resolves them as here, through the Agent's Run
 * record on this backend while the app's list is read in full (wholeAgentId);
 * otherwise whole, which always works (#2924). */
async function holderIds(result, { backend, requestBackend, registry }) {
  const holders = registry?.state !== "available" ? [] : [...new Set(result.repositories.flatMap((repository) =>
    (repository.storage?.checkouts ?? []).flatMap(({ reclaim }) => (reclaim?.hold ? releasingAgents(reclaim) : []))
      .map(({ agentId }) => agentId)))];
  const recorded = await Promise.all(holders.map((agentId) => listRunRecords({ backend, requestBackend, selector: agentId })
    .then((read) => !read.error && read.page.runs.some((entry) => entry.agentId === agentId), () => false)));
  const short = new Set(holders.filter((_agentId, index) => recorded[index]));
  return (agentId) => (short.has(agentId) ? shortId(agentId) : agentId);
}

function checkoutState(checkout, backendId, holderId) {
  if (checkout.main) return "";
  if (!checkout.reclaim) return "not created by Dure";
  if (checkout.reclaim.hold) {
    const [first, ...others] = releaseCommands(checkout.reclaim, backendId, holderId);
    if (!first) return holdLabel(checkout.reclaim);
    return `${holdLabel(checkout.reclaim)}; ${others.length === 0 ? `remove it with ${first}`
      : `remove them with ${[first, ...others].join(", ")}`}`;
  }
  return `reclaimable · ${REASON_LABELS[checkout.reclaimReason] ?? "no session"}`;
}

/** The checkouts a measurement cut off by its time limit left over. */
function unmeasured(repository) {
  return repository.storage?.unmeasured ?? [];
}

/** What measures or checks one repository alone, when others took the time,
 * naming its project as text does (projectWords). Measuring every project
 * lists them all. */
function aloneCommand(result, repository, command, backendId) {
  const word = projectWords(result.repositories.flatMap((each) => each.projects));
  return result.repositories.length > 1
    ? dureCommandLine([...command, "--project", word(repository.projects[0].id), "--backend", backendId])
    : null;
}

function isReclaimable(checkout) {
  return Boolean(checkout.reclaim) && checkout.reclaim.hold === null;
}

function isIgnoredFilesHeld(checkout) {
  return Boolean(checkout.reclaim) && checkout.reclaim.hold === "ignored_files";
}

function sum(values) {
  return values.reduce((total, value) => total + value, 0);
}

function formatWorktreeTotal(checkouts) {
  const known = checkouts
    .map((checkout) => checkout.reclaim.sizeBytes)
    .filter((size) => typeof size === "number");
  if (known.length === 0) return "";
  const total = formatBytes(sum(known));
  return known.length === checkouts.length ? `, ${total}` : `, at least ${total}`;
}

function formatWorktreeRowSize(sizeBytes) {
  return typeof sizeBytes === "number" ? formatBytes(sizeBytes) : "—";
}

function matchingWorktrees(result, predicate, includeIgnored = false) {
  return result.repositories.flatMap((repository) =>
    repository.storage
      ? repository.storage.checkouts.filter(predicate).map((checkout) => ({
          kind: "worktree",
          includeIgnored,
          projectId: repository.projects[0].id,
          label: checkoutLabel(repository.storage, checkout),
          checkout,
        }))
      : [],
  );
}

const reclaimableWorktrees = (result) => matchingWorktrees(result, isReclaimable, false);
const ignoredFilesWorktrees = (result) => matchingWorktrees(result, isIgnoredFilesHeld, true);

/** Every reclaimable ignored `CACHEDIR.TAG` build output folder in a merged,
 * unused linked worktree (#2685). */
function reclaimableBuildOutputs(result) {
  return result.repositories.flatMap((repository) =>
    repository.storage
      ? repository.storage.checkouts.flatMap((checkout) =>
          (checkout.reclaimableBuildOutputs ?? []).map((candidate) => ({
            kind: "build_output",
            projectId: repository.projects[0].id,
            label: `${checkoutLabel(repository.storage, checkout)}/${candidate.relativePath}`,
            checkout,
            candidate,
          })),
        )
      : [],
  );
}

function storeBackupLines(result) {
  const backups = result.storeBackups;
  if (!backups || !Number.isSafeInteger(backups.count) || backups.count <= 0 || !Number.isFinite(backups.bytes)) {
    return [];
  }
  return [
    `Store backups ${formatBytes(backups.bytes)} in ${backups.count} migration backup${backups.count === 1 ? "" : "s"}`,
  ];
}

function projectNames(repository) {
  return repository.projects.map((project) => project.displayName).join(", ");
}

function volumeLines(result) {
  const volumes = new Map();
  for (const repository of result.repositories) {
    const volume = repository.storage?.volume;
    if (!volume) continue;
    const known = volumes.get(volume.id) ?? { volume, names: [] };
    known.names.push(projectNames(repository));
    volumes.set(volume.id, known);
  }
  const describe = ({ freeBytes, totalBytes }) =>
    `${formatBytes(freeBytes)} free of ${formatBytes(totalBytes)}` +
    (totalBytes > 0 ? ` (${Math.round((freeBytes / totalBytes) * 100)}%)` : "");
  if (volumes.size === 0) return ["Free space   unknown"];
  if (volumes.size === 1) return [`Free space   ${describe([...volumes.values()][0].volume)}`];
  return [
    "Free space",
    ...[...volumes.values()].map(({ volume, names }) => `  ${describe(volume)} · ${names.join(", ")}`),
  ];
}

function isBuildOutputIncomplete(checkout) {
  return checkout.buildOutputIncomplete === true;
}

/** One line per checkout: what it holds, where it is and its state. */
function checkoutRow(storage, checkout, backendId, holderId) {
  const incomplete = isBuildOutputIncomplete(checkout);
  const size = incomplete
    ? (checkout.buildOutputBytes > 0 ? `≥${formatBytes(checkout.buildOutputBytes)}` : "—")
    : formatBytes(checkout.buildOutputBytes);
  const baseState = checkoutState(checkout, backendId, holderId);
  const state = incomplete && !baseState
    ? (checkout.buildOutputBytes > 0 ? "not measured in full" : "not measured")
    : baseState;
  return {
    bytes: checkout.buildOutputBytes,
    size,
    label: checkoutLabel(storage, checkout),
    state,
  };
}

function unmeasuredRow(storage, checkout) {
  const bytes = checkout.buildOutputAtLeastBytes;
  return {
    bytes,
    size: bytes > 0 ? `≥${formatBytes(bytes)}` : "",
    label: checkoutLabel(storage, checkout),
    state: bytes > 0 ? "not measured in full" : "not measured",
  };
}

function buildOutputLine(building, left, count, timedOut) {
  const bytes = formatBytes(sum(building.map((row) => row.bytes)));
  if (left === 0) return `  Build output ${bytes} in ${building.length} of ${count} checkouts`;
  return `  Build output ${building.length > 0 ? `at least ${bytes}` : "unknown"}; ` +
    `${left} of ${count} checkouts ${timedOut ? "not measured in time" : "not measured in full"}`;
}

function repositoryLines(result, repository, { all, backendId, holderId }) {
  const lines = [projectNames(repository)];
  if (!repository.storage) {
    lines.push(`  Not measured: ${repository.error.message} (${repository.error.code})`);
    const alone = repository.error.code === "worktree_scan_stopped"
      ? aloneCommand(result, repository, ["storage"], backendId)
      : null;
    if (alone) lines.push(`  Measure it alone: ${alone}`);
    return lines;
  }
  const { storage } = repository;
  lines.push(`  ${storage.repositoryPath}`);
  const left = unmeasured(repository);
  const incompleteBuildOutputs = storage.checkouts.filter(isBuildOutputIncomplete).length;
  const incompleteCount = left.length + incompleteBuildOutputs;
  const rows = [
    ...storage.checkouts.map((checkout) => checkoutRow(storage, checkout, backendId, holderId)),
    ...left.map((checkout) => unmeasuredRow(storage, checkout)),
  ].sort((one, other) => other.bytes - one.bytes);
  const building = rows.filter((row) => row.bytes > 0);
  lines.push(buildOutputLine(building, incompleteCount, rows.length, left.length > 0));
  const ordered = all ? rows : building;
  const shown = all ? ordered : ordered.slice(0, LARGEST_ROWS);
  const sizeWidth = Math.max(9, ...shown.map((row) => row.size.length));
  const width = Math.max(0, ...shown.map((row) => row.label.length));
  for (const { size, label, state } of shown) {
    lines.push(`    ${size.padStart(sizeWidth)}  ${state ? `${label.padEnd(width)}  ${state}` : label}`);
  }
  if (ordered.length > shown.length) {
    lines.push(`    … ${ordered.length - shown.length} more with build output (--all lists every worktree)`);
  }
  const reclaimable = storage.checkouts.filter(isReclaimable);
  if (reclaimable.length > 0) {
    lines.push(
      `  Reclaimable ${reclaimable.length} worktree${reclaimable.length === 1 ? "" : "s"}` +
        formatWorktreeTotal(reclaimable),
    );
  }
  const ignored = storage.checkouts.filter(isIgnoredFilesHeld);
  if (ignored.length > 0) {
    lines.push(
      `  Kept for ignored files ${ignored.length} worktree${ignored.length === 1 ? "" : "s"}` +
        formatWorktreeTotal(ignored),
    );
  }
  const buildOutputs = storage.checkouts.flatMap((checkout) => checkout.reclaimableBuildOutputs ?? []);
  if (buildOutputs.length > 0) {
    lines.push(
      `  Reclaimable build output ${buildOutputs.length} folder${buildOutputs.length === 1 ? "" : "s"}, ` +
        formatBytes(sum(buildOutputs.map((candidate) => candidate.sizeBytes ?? 0))) +
        " (merged, unused; code stays)",
    );
  }
  const alone = incompleteCount > 0 ? aloneCommand(result, repository, ["storage"], backendId) : null;
  if (alone) lines.push(`  Measure it alone: ${alone}`);
  return lines;
}

/** `backendId` is the backend that answered, for the commands printed, and
 * `timeLimitMs` how long it was asked to measure. */
/** `holderId` gives each stopped holder's ID as the hint that removes it names it
 * (holderIds); whole when not given. */
export function formatStorage(
  result,
  { all = false, backendId, timeLimitMs, conversationsError, holderId = (id) => id } = {},
) {
  const backupLines = storeBackupLines(result);
  if (result.repositories.length === 0) {
    return [
      ...backupLines,
      "No projects are registered on this backend.",
      ...conversationLines(result.conversations, conversationsError, formatBytes),
    ].join("\n");
  }
  const lines = [...volumeLines(result), ...backupLines];
  const hasUnmeasured = result.repositories.some((repository) => unmeasured(repository).length > 0);
  const hasIncompleteBuildOutput = result.repositories.some((repository) =>
    (repository.storage?.checkouts ?? []).some(isBuildOutputIncomplete),
  );
  if (hasUnmeasured && Number.isFinite(timeLimitMs)) {
    lines.push(
      `Not complete: time ran out after ${seconds(timeLimitMs)}. A size with ≥ is what was read by then.`,
    );
  } else if (hasUnmeasured || hasIncompleteBuildOutput) {
    lines.push(
      "Not complete: some build output could not be measured in full. A size with ≥ is what was read.",
    );
  }
  for (const repository of result.repositories) {
    lines.push("", ...repositoryLines(result, repository, { all, backendId, holderId }));
  }
  lines.push(...conversationLines(result.conversations, conversationsError, formatBytes));
  const hasClean = reclaimableWorktrees(result).length > 0 || reclaimableBuildOutputs(result).length > 0;
  if (hasClean) {
    lines.push("", "See what can go: dure storage reclaim. Add --yes to remove them, --project PROJECT for one project (branches are kept).");
  } else if (ignoredFilesWorktrees(result).length > 0) {
    lines.push("", "See what can go: dure storage reclaim. Add --include-ignored --yes to remove worktrees with ignored files, --project PROJECT for one project (branches are kept).");
  }
  return lines.join("\n");
}

/** Repositories that `storage.inspect` could not list or read. */
function erroredRepositories(result) {
  return result.repositories.filter((repository) => !repository.storage && repository.error);
}

/** The linked worktrees the time ran out for, which may be reclaimable too. */
function uncheckedWorktrees(result) {
  return result.repositories.flatMap((repository) => {
    const worktrees = unmeasured(repository).filter((checkout) => !checkout.main);
    return worktrees.length > 0 ? [{ repository, worktrees }] : [];
  });
}

function uncheckedLines(result, backendId) {
  const unchecked = uncheckedWorktrees(result);
  const errored = erroredRepositories(result);
  const timedOut = errored.filter((repository) => repository.error.code === "worktree_scan_stopped");
  const failed = errored.filter((repository) => repository.error.code !== "worktree_scan_stopped");
  const lines = [];
  if (unchecked.length > 0 || timedOut.length > 0) {
    lines.push(
      "",
      "Not checked, because time ran out:",
      ...unchecked.map(({ repository, worktrees }) => {
        const alone = aloneCommand(result, repository, ["storage", "reclaim"], backendId);
        return `  ${worktrees.length} worktree${worktrees.length === 1 ? "" : "s"} of ` +
          `${projectNames(repository)}${alone ? `: ${alone}` : ""}`;
      }),
      ...timedOut.map((repository) => {
        const alone = aloneCommand(result, repository, ["storage", "reclaim"], backendId);
        return `  ${projectNames(repository)}${alone ? `: ${alone}` : ""}`;
      }),
    );
  }
  if (failed.length > 0) {
    lines.push(
      "",
      "Not checked:",
      ...failed.map(
        (repository) =>
          `  ${projectNames(repository)}: ${repository.error.message} (${repository.error.code})`,
      ),
    );
  }
  return lines;
}

/** The same for `--json`; absent when every worktree and project was checked. */
function uncheckedRecord(result) {
  const unchecked = uncheckedWorktrees(result).flatMap(({ repository, worktrees }) =>
    worktrees.map(({ path, branch }) => ({ projectId: repository.projects[0].id, path, branch })));
  const uncheckedProjects = erroredRepositories(result).flatMap((repository) =>
    repository.projects.map((project) => ({
      projectId: project.id,
      error: repository.error,
    })),
  );
  return {
    ...(unchecked.length > 0 ? { unchecked } : {}),
    ...(uncheckedProjects.length > 0 ? { uncheckedProjects } : {}),
  };
}

function reclaimCommand(project, backendId, includeIgnored = false) {
  return dureCommandLine([
    "storage",
    "reclaim",
    ...(project ? ["--project", project] : []),
    ...(includeIgnored ? ["--include-ignored"] : []),
    "--backend",
    backendId,
    "--yes",
  ]);
}

function worktreePlanSection(heading, rows, detail) {
  if (rows.length === 0) return [];
  const total = formatWorktreeTotal(rows.map((row) => row.checkout));
  const width = Math.max(...rows.map((row) => row.label.length));
  return [
    `${heading} ${rows.length} worktree${rows.length === 1 ? "" : "s"}${total}`,
    ...rows.map(
      (row) =>
        `  ${formatWorktreeRowSize(row.checkout.reclaim.sizeBytes).padStart(9)}  ${row.label.padEnd(width)}  ${detail(row)}`,
    ),
  ];
}

function formatReclaimPlan(rows, ignoredRows, buildOutputs, project, backendId) {
  if (rows.length === 0 && ignoredRows.length === 0 && buildOutputs.length === 0) return "Nothing to reclaim.";
  const buildWidth = buildOutputs.length > 0 ? Math.max(...buildOutputs.map((item) => item.label.length)) : 0;
  const sections = [
    worktreePlanSection("Reclaimable", rows, (row) => REASON_LABELS[row.checkout.reclaimReason] ?? "no session"),
    buildOutputs.length === 0
      ? []
      : [
          `Reclaimable build output ${buildOutputs.length} folder${buildOutputs.length === 1 ? "" : "s"}, ${formatBytes(sum(buildOutputs.map((row) => row.candidate.sizeBytes ?? 0)))}`,
          ...buildOutputs.map(
            (row) =>
              `  ${formatBytes(row.candidate.sizeBytes ?? 0).padStart(9)}  ${row.label.padEnd(buildWidth)}  build output only · merged (code and commits stay)`,
          ),
        ],
    worktreePlanSection("Kept for ignored files", ignoredRows, (row) => holdLabel(row.checkout.reclaim)),
  ].filter((section) => section.length > 0);
  const lines = sections.flatMap((section, index) => (index === 0 ? section : ["", ...section]));
  lines.push("");
  if (rows.length > 0 || buildOutputs.length > 0) {
    lines.push(`Remove them with ${reclaimCommand(project, backendId)}. Branches and commits are kept.`);
    if (ignoredRows.length > 0) {
      lines.push(`Remove the worktrees with ignored files too with ${reclaimCommand(project, backendId, true)}.`);
    }
  } else {
    lines.push(
      `Remove them, including their ignored files, with ${reclaimCommand(project, backendId, true)}. Branches and commits are kept.`,
    );
  }
  return lines.join("\n");
}

function outcomeLine(row, outcome) {
  switch (outcome.outcome) {
    case "removed":
      return `  removed ${row.label} (${formatBytes(outcome.freedBytes)})`;
    case "kept":
      return `  kept ${row.label}: ${holdLabel(outcome)}`;
    default:
      return `  failed ${row.label}: ${outcome.message} (${outcome.code})`;
  }
}

/** What was removed, and the worktrees that were never checked for it. */
function removalReport(results, inspected, profile) {
  const removed = results.filter((result) => result.outcome.outcome === "removed");
  const removedWorktrees = removed.filter((result) => result.kind !== "build_output");
  const removedBuildOutputs = removed.filter((result) => result.kind === "build_output");
  const parts = [];
  if (removedWorktrees.length > 0 || removedBuildOutputs.length === 0) {
    parts.push(`${removedWorktrees.length} worktree${removedWorktrees.length === 1 ? "" : "s"}`);
  }
  if (removedBuildOutputs.length > 0) {
    parts.push(`${removedBuildOutputs.length} build output folder${removedBuildOutputs.length === 1 ? "" : "s"}`);
  }
  return [
    `Removed ${parts.join(" and ")}, freed ` +
      formatBytes(sum(removed.map((result) => result.outcome.freedBytes))),
    ...uncheckedLines(inspected, profile.id),
  ].join("\n");
}

function resultRecord({ kind, projectId, checkout, candidate, outcome }) {
  if (kind === "build_output") {
    return {
      kind: "build_output",
      projectId,
      path: `${checkout.path}/${candidate.relativePath}`,
      checkoutPath: candidate.checkoutPath,
      relativePath: candidate.relativePath,
      ...outcome,
    };
  }
  return { projectId, path: checkout.path, ...outcome };
}

/** Removes the offered worktrees and build outputs one request at a time,
 * reporting each as it returns, so a request cut off by its deadline loses no
 * earlier result. */
async function removeWorktrees(
  rows,
  request,
  { json, inspected, output, errorOutput, profile, skippedIgnored = [], project },
) {
  const results = [];
  const worktreeCount = rows.filter((row) => row.kind !== "build_output").length;
  const buildOutputCount = rows.length - worktreeCount;
  if (!json) {
    const what = [
      ...(worktreeCount > 0 ? [`${worktreeCount} worktree${worktreeCount === 1 ? "" : "s"}`] : []),
      ...(buildOutputCount > 0 ? [`${buildOutputCount} build output folder${buildOutputCount === 1 ? "" : "s"}`] : []),
    ].join(" and ");
    output(`Removing ${what}, one at a time:`);
  }
  for (const row of rows) {
    let outcome;
    try {
      const ignoredDigest = row.includeIgnored ? row.checkout.reclaim.ignoredFiles?.digest : undefined;
      if (row.includeIgnored && (typeof ignoredDigest !== "string" || ignoredDigest.length === 0)) {
        throw new Error("the backend's answer named no ignored-file digest");
      }
      const body = row.kind === "build_output"
        ? { schemaVersion: 1, projectId: row.projectId, buildOutputs: [row.candidate] }
        : {
            schemaVersion: 1,
            projectId: row.projectId,
            instances: [row.checkout.reclaim.instance],
            ...(ignoredDigest ? { includeIgnored: [ignoredDigest] } : {}),
          };
      const response = await request("storage.reclaim", body);
      outcome = response.outcomes[0];
      if (!outcome || typeof outcome.outcome !== "string") {
        throw new Error("the backend's answer named no outcome");
      }
    } catch (error) {
      const report = backendRequestErrorReport(error, profile);
      // A backend that answered with an error refused the request, unless
      // the error is its own deadline: the removal may still be under way,
      // as it may be whenever the answer was lost or unreadable.
      const refused =
        report.error.code === "backend_transport_remote_error" &&
        report.error.remoteCode !== "backend_request_deadline_exceeded";
      const unknownPath = row.kind === "build_output"
        ? `${row.checkout.path}/${row.candidate.relativePath}`
        : row.checkout.path;
      if (json) {
        output(
          JSON.stringify({
            schemaVersion: 1,
            results: results.map(resultRecord),
            ...uncheckedRecord(inspected),
            ...(refused ? {} : { unknown: { projectId: row.projectId, path: unknownPath } }),
            error: report.error,
          }),
        );
      } else {
        if (!refused) {
          output(`  unknown ${row.label}: it may have been removed; check with dure storage`);
        }
        output(removalReport(results, inspected, profile));
        errorOutput(errorText(report, "remove worktrees", profile));
      }
      return results.length === 0 && refused ? 2 : 1;
    }
    const result = { ...row, outcome };
    results.push(result);
    if (!json) output(outcomeLine(row, result.outcome));
  }
  const skippedNote =
    !json && skippedIgnored.length > 0
      ? [
          "",
          `Kept ${skippedIgnored.length} worktree${skippedIgnored.length === 1 ? "" : "s"} with ignored files. ` +
            `Inspect with dure storage reclaim, or add --include-ignored: ${reclaimCommand(project, profile.id, true)}`,
        ]
      : [];
  output(
    json
      ? JSON.stringify({ schemaVersion: 1, results: results.map(resultRecord), ...uncheckedRecord(inspected) })
      : [removalReport(results, inspected, profile), ...skippedNote].join("\n"),
  );
  return results.some((result) => result.outcome.outcome === "failed") ? 1 : 0;
}

function seconds(milliseconds) {
  return `${Math.round(milliseconds / 1_000)} seconds`;
}

/** How long to measure for an answer within `deadlineMs`, or undefined for a
 * backend that measures everything or fails at its own deadline. */
function timeLimit(profile, deadlineMs) {
  if (!profile.expected.capabilities.includes(TIME_LIMIT_CAPABILITY)) return undefined;
  return deadlineMs - Math.min(ANSWER_RESERVE_MS, Math.floor(deadlineMs / 2));
}

/** Awaits `work`, calling `notice` once if it is still under way after a moment. */
async function whenSlow(work, notice) {
  const timer = setTimeout(notice, SLOW_NOTICE_MS);
  try {
    return await work;
  } finally {
    clearTimeout(timer);
  }
}

const DEADLINE_CODES = new Set(["backend_transport_timeout", "backend_request_deadline_exceeded"]);

function errorText(report, action, profile) {
  const { code, remoteCode, message, capability } = report.error;
  if (
    code === "backend_transport_capability_missing" ||
    code === "backend_transport_profile_capability_missing"
  ) {
    return `This backend is too old for this dure storage (${capability ?? STORAGE_CAPABILITY}). ${backendUpdateAdvice(profile)}.`;
  }
  if ((remoteCode ?? code) === "storage_busy") {
    return "Another storage scan is running on this backend; try again shortly.";
  }
  if (code === "backend_transport_output_limit") {
    return "The storage report is larger than the CLI reads at once (2 MiB). Narrow it with --project PROJECT; dure projects list shows them.";
  }
  if ((remoteCode ?? code) === "backend_project_not_found") {
    return "No project with that name or ID is registered on this backend. dure projects list shows the registered projects.";
  }
  return `Could not ${action}: ${message} (${remoteCode ?? code}).`;
}

/** Runs `dure storage` or `dure storage reclaim` and returns the exit status. */
export async function runStorageCommand(
  args,
  {
    resolveBackend,
    requestBackend = performBackendProfileRequest,
    loadRegistry = () => undefined,
    output = (text) => process.stdout.write(`${text}\n`),
    errorOutput = (text) => process.stderr.write(`${text}\n`),
  },
) {
  const parsed = parseStorageCommand(args);
  if (parsed.action === "help") {
    output(STORAGE_HELP);
    return 0;
  }
  let backend;
  try {
    backend = await resolveBackend({
      backend: parsed.backend,
      backendSpecified: parsed.backend !== undefined,
    });
    if (backend.error) throw backend.error;
    const request = async (operation, body, capabilities = [STORAGE_CAPABILITY]) =>
      (
        await requestBackend(
          backend.profile,
          { operation, body, requiredCapabilities: capabilities },
          {
            ...backend.transportOptions,
            deadlineMs: BACKEND_WORKFLOW_DEADLINE_MS,
            maxResponseBytes: MAX_RESPONSE_BYTES,
          },
        )
      ).result;
    const project = await wholeProjectId(parsed.project, { backend, requestBackend });
    if (project.error) {
      if (parsed.json) output(JSON.stringify({ schemaVersion: 1, error: project.error }));
      else errorOutput(project.error.message);
      return 2;
    }
    const deadlineMs = Math.min(STORAGE_DEADLINE_MS, backend.profile.deadlineMs);
    const timeLimitMs = timeLimit(backend.profile, deadlineMs);
    const startedAt = Date.now();
    const partialBuildOutput = backend.profile.expected.capabilities.includes(
      PARTIAL_BUILD_OUTPUT_CAPABILITY,
    );
    const reclaimOnly = parsed.action === "reclaim" &&
      backend.profile.expected.capabilities.includes(RECLAIM_ONLY_CAPABILITY);
    const measuring = request(
      "storage.inspect",
      {
        schemaVersion: 1,
        ...(project.projectId ? { projectId: project.projectId } : {}),
        ...(timeLimitMs === undefined ? {} : { timeLimitMs }),
        ...(partialBuildOutput ? { partialBuildOutput: true } : {}),
        ...(reclaimOnly ? { reclaimOnly: true } : {}),
      },
      [
        STORAGE_CAPABILITY,
        ...(timeLimitMs === undefined ? [] : [TIME_LIMIT_CAPABILITY]),
        ...(partialBuildOutput ? [PARTIAL_BUILD_OUTPUT_CAPABILITY] : []),
        ...(reclaimOnly ? [RECLAIM_ONLY_CAPABILITY] : []),
      ],
    );
    const inspected = await (parsed.json ? measuring : whenSlow(measuring, () => errorOutput(
      `Measuring build output. This can take up to ${seconds(timeLimitMs ?? deadlineMs)} on a large host.`,
    )));
    if (parsed.action === "inspect") {
      let conversations;
      let conversationsError;
      if (backend.profile.expected.capabilities.includes(CONVERSATIONS_CAPABILITY)) {
        const remainingMs = timeLimitMs === undefined
          ? undefined
          : Math.max(0, timeLimitMs - (Date.now() - startedAt));
        const mode = remainingMs !== undefined && remainingMs < MIN_CONVERSATIONS_MEASURE_MS
          ? "cached"
          : "measure";
        try {
          conversations = await request(
            "storage.conversations.inspect",
            {
              schemaVersion: 1,
              mode,
              ...(project.projectId ? { projectId: project.projectId } : {}),
              ...(mode === "measure" && remainingMs !== undefined ? { timeLimitMs: remainingMs } : {}),
            },
            [CONVERSATIONS_CAPABILITY],
          );
        } catch (error) {
          conversationsError = errorText(
            backendRequestErrorReport(error, backend.profile),
            "measure conversations",
            backend.profile,
          );
        }
      }
      const combined = conversations ? { ...inspected, conversations } : inspected;
      output(parsed.json ? JSON.stringify(combined) : formatStorage(combined, {
        ...parsed,
        backendId: backend.profile.id,
        timeLimitMs,
        conversationsError,
        holderId: await holderIds(inspected, { backend, requestBackend, registry: loadRegistry() }),
      }));
      return 0;
    }
    const rows = reclaimableWorktrees(inspected);
    const ignoredRows = ignoredFilesWorktrees(inspected);
    const selectedWorktrees = parsed.includeIgnored ? [...rows, ...ignoredRows] : rows;
    const removedPaths = new Set(selectedWorktrees.map((row) => row.checkout.path));
    const buildOutputs = reclaimableBuildOutputs(inspected).filter(
      (row) => !removedPaths.has(row.checkout.path),
    );
    if (!parsed.yes || (selectedWorktrees.length === 0 && buildOutputs.length === 0)) {
      const notChecked = uncheckedLines(inspected, backend.profile.id);
      const checkedAny = inspected.repositories.some(
        (repository) => (repository.storage?.checkouts?.length ?? 0) > 0,
      );
      const planLines =
        rows.length === 0 &&
        ignoredRows.length === 0 &&
        buildOutputs.length === 0 &&
        !checkedAny &&
        notChecked.length > 0
          ? notChecked.slice(1)
          : [
              formatReclaimPlan(rows, ignoredRows, buildOutputs, project.word, backend.profile.id),
              ...notChecked,
            ];
      output(
        parsed.json
          ? JSON.stringify({
              schemaVersion: 1,
              reclaimable: rows.map(({ projectId, checkout }) => ({
                projectId,
                path: checkout.path,
                branch: checkout.branch,
                sizeBytes: checkout.reclaim.sizeBytes,
                reason: checkout.reclaimReason,
              })),
              ...(ignoredRows.length > 0
                ? {
                    keptForIgnoredFiles: ignoredRows.map(({ projectId, checkout }) => ({
                      projectId,
                      path: checkout.path,
                      branch: checkout.branch,
                      sizeBytes: checkout.reclaim.sizeBytes,
                      ignoredFiles: checkout.reclaim.ignoredFiles,
                    })),
                  }
                : {}),
              ...(buildOutputs.length > 0
                ? {
                    reclaimableBuildOutputs: buildOutputs.map(({ projectId, checkout, candidate }) => ({
                      projectId,
                      checkoutPath: candidate.checkoutPath,
                      relativePath: candidate.relativePath,
                      branch: checkout.branch,
                      sizeBytes: candidate.sizeBytes,
                    })),
                  }
                : {}),
              ...uncheckedRecord(inspected),
            })
          : planLines.join("\n"),
      );
      return 0;
    }
    return await removeWorktrees([...selectedWorktrees, ...buildOutputs], request, {
      json: parsed.json,
      inspected,
      output,
      errorOutput,
      profile: backend.profile,
      skippedIgnored: parsed.includeIgnored ? [] : ignoredRows,
      project: project.word,
    });
  } catch (error) {
    const report = backendRequestErrorReport(error, backend?.profile);
    if (parsed.json) output(JSON.stringify(report));
    else if (
      // The backend was found, so the measurement is what took the time.
      backend && !backend.error && !parsed.project &&
      DEADLINE_CODES.has(report.error.remoteCode ?? report.error.code)
    ) {
      errorOutput("Measuring every project on this host took too long. Measure one with --project PROJECT; dure projects list shows them.");
    } else errorOutput(errorText(report, "measure storage", backend?.profile));
    return 2;
  }
}
