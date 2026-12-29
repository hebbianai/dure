import { dureCommandLine } from "./dure-command-line.mjs";
import { projectWords } from "./project-selector.mjs";

const HOLD_LABELS = {
  in_use: "in use",
  locked: "locked",
  contains_checkout: "holds another checkout",
  dirty: "uncommitted changes",
  detached_unreachable: "commits on no branch",
  ignored_files: "ignored files",
  unavailable: "could not check",
};

export const REASON_LABELS = { merged: "merged", no_session: "no session" };

const GIB = 1024 ** 3;
const MIB = 1024 ** 2;

export function formatBytes(bytes) {
  if (bytes >= GIB) return `${(bytes / GIB).toFixed(1)} GiB`;
  if (bytes >= MIB) return `${Math.round(bytes / MIB)} MiB`;
  return `${Math.round(bytes / 1024)} KiB`;
}

export function sum(values) {
  return values.reduce((total, value) => total + value, 0);
}

/** Why a worktree stays. One in use says who holds it; one kept for ignored
 * files names them. `heldBy` and `ignoredFiles` are absent when the backend
 * predates them or has none to name. */
export function holdLabel({ hold, heldBy, ignoredFiles }) {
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

/** The checkouts a measurement cut off by its time limit left over. */
export function unmeasured(repository) {
  return repository.storage?.unmeasured ?? [];
}

export function projectNames(repository) {
  return repository.projects.map((project) => project.displayName).join(", ");
}

/** What measures or checks one repository alone, when others took the time,
 * naming its project as text does (projectWords). Measuring every project
 * lists them all. */
export function aloneCommand(result, repository, command, backendId) {
  const word = projectWords(result.repositories.flatMap((each) => each.projects));
  return result.repositories.length > 1
    ? dureCommandLine([...command, "--project", word(repository.projects[0].id), "--backend", backendId])
    : null;
}

export function formatWorktreeTotal(checkouts) {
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

export function uncheckedLines(result, backendId) {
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
export function uncheckedRecord(result) {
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

export function reclaimCommand(project, backendId, includeIgnored = false) {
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

export function formatReclaimPlan(rows, ignoredRows, buildOutputs, project, backendId) {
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

export function outcomeLine(row, outcome) {
  switch (outcome.outcome) {
    case "removed":
      return `  removed ${row.label} (${formatBytes(outcome.freedBytes)})`;
    case "kept":
      return `  kept ${row.label}: ${holdLabel(outcome)}`;
    default:
      return `  failed ${row.label}: ${outcome.message} (${outcome.code})`;
  }
}

/** What was removed, and the worktrees or projects that were never checked for it. */
export function removalReport(results, inspected, profile) {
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

export function resultRecord({ kind, projectId, checkout, candidate, outcome }) {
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
