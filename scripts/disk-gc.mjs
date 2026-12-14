#!/usr/bin/env node
/**
 * Build-output reclamation CLI.
 *
 *   pnpm disk:status                     free space and what could be reclaimed
 *   pnpm disk:gc                         print the plan only (dry-run default)
 *   pnpm disk:gc --apply                 reclaim the safe tier (landed, clean, idle)
 *   pnpm disk:gc --apply --all           reclaim everything eligible, not to a goal
 *   pnpm disk:gc --apply --aggressive    include idle unlanded or dirty worktrees
 *   pnpm disk:gc --worktree /abs/path    plan exactly one registered worktree
 *   pnpm disk:gc --json                  machine-readable report
 *
 * It is a dry-run by default because a destructive tool should delete nothing
 * unless asked. The automatic path, admission before a build on a shared
 * build host, turns apply on explicitly in `ensureHeadroom`. The floor and
 * goal default to this host's (`build-storage-host.mjs`).
 */

import { fileURLToPath } from "node:url";
import { enterBackgroundCpuPriority } from "./lib/background-cpu-priority.mjs";
import {
  buildStorageReservationDiagnostics,
  formatBuildStorageReservationDiagnostics,
} from "./lib/build-storage-diagnostics.mjs";
import { buildStoragePolicy } from "./lib/build-storage-host.mjs";
import { inspectBuildStorageReservations } from "./lib/build-storage-reservation.mjs";
import { reclaimCargoCaches } from "./lib/cargo-cache-reclaim.mjs";
import {
  DiskGcScopeError,
  parseWorktreeScope,
} from "./lib/disk-gc-scope.mjs";
import { formatBytes, reclaim } from "./lib/disk-reclaim.mjs";
import { GIB } from "./lib/disk-space.mjs";

export const DISK_GC_HELP = `Usage: pnpm disk:gc [options]

Build-output reclamation is a dry-run unless --apply is present.
It only removes generated target directories and never removes Git worktrees.
Aggressive mode overrides Git-state heuristics; it does not override live activity
or Dure session references.

Options:
  --worktree <absolute path>  Limit discovery, planning, and apply to one exact
                              registered Git worktree
  --apply                     Apply the selected plan
  --all                       Select every eligible target in scope
  --aggressive                Include idle unlanded or dirty worktrees in scope
  --cache-only                Reclaim only compiler caches under Cargo locks;
                              requires --worktree, preserves open panes and runtimes
                              may discard unpacked macOS Rust debug objects
  --floor=<GiB>               Override this host's free-space floor
  --goal=<GiB>                Override this host's free-space goal
  --json                      Emit a machine-readable report
  --status                    Show status only
  --help                      Show this help`;

function numberFlag(arguments_, name, fallback) {
  const flag = arguments_.find((argument) =>
    argument.startsWith(`--${name}=`),
  );
  if (!flag) return fallback;
  const value = Number(flag.slice(`--${name}=`.length));
  return Number.isFinite(value) && value > 0 ? value * GIB : fallback;
}

function publicEntry({ path, bytes, tier, kind, lifecycle }) {
  return { path, bytes, tier, kind, ...(lifecycle ? { lifecycle } : {}) };
}

function publicRemoval(entry) {
  return { ...publicEntry(entry), worktree: entry.worktree };
}

function publicOutcome({ path, phase, reason, worktree, kind }) {
  return {
    ...(path ? { path } : {}),
    ...(phase ? { phase } : {}),
    reason,
    ...(worktree ? { worktree } : {}),
    ...(kind ? { kind } : {}),
  };
}

export function publicDiskGcReport(report, reservations = null) {
  return {
    ...report,
    ...(reservations ? { reservations } : {}),
    plan: {
      ...report.plan,
      selected: report.plan.selected.map(publicEntry),
    },
    removed: report.removed.map(publicRemoval),
    refused: report.refused.map(publicOutcome),
    skipped: report.skipped.map(publicOutcome),
  };
}

export function diskGcExitCode(report) {
  return report.applied &&
    (!report.satisfied || report.refused.length > 0)
    ? 1
    : 0;
}

function publicScopeError(error) {
  return {
    applied: false,
    error: { code: error.code, message: error.message },
    scope: {
      kind: "worktree",
      ...(error.path ? { requestedPath: error.path } : {}),
    },
  };
}

/** What the host policy means for automatic reclamation, in the status. */
const HOST_LABELS = Object.freeze({
  shared: "shared build host — builds reclaim landed, clean, idle outputs automatically",
  personal: "personal — builds never remove other worktrees' outputs",
  disposable: "disposable runner — builds keep no floor",
});

export function main(
  arguments_ = process.argv.slice(2),
  { environment = process.env, policy = buildStoragePolicy } = {},
) {
  const json = arguments_.includes("--json");
  if (arguments_.includes("--help")) {
    console.log(DISK_GC_HELP);
    return 0;
  }

  const apply = arguments_.includes("--apply");
  const statusOnly = arguments_.includes("--status");
  let host;
  try {
    host = policy({ environment });
  } catch (error) {
    if (json) {
      console.log(JSON.stringify({
        applied: false, error: { code: "build-host-policy-invalid", message: error.message },
      }, null, 2));
    } else {
      console.error(`disk:gc refused: ${error.message}`);
    }
    return 2;
  }
  let report;
  try {
    const worktree = parseWorktreeScope(arguments_);
    const reclaimSelected = arguments_.includes("--cache-only") ? reclaimCargoCaches : reclaim;
    report = reclaimSelected({
      apply: apply && !statusOnly,
      aggressive: arguments_.includes("--aggressive"),
      all: arguments_.includes("--all") || statusOnly,
      floorBytes: numberFlag(arguments_, "floor", host.floorBytes),
      goalBytes: numberFlag(arguments_, "goal", host.goalBytes),
      worktree,
    });
  } catch (error) {
    if (!(error instanceof DiskGcScopeError)) throw error;
    if (json) {
      console.log(JSON.stringify(publicScopeError(error), null, 2));
    } else {
      console.error(`disk:gc refused: ${error.message}`);
    }
    return 2;
  }
  let reservations;
  try {
    reservations = buildStorageReservationDiagnostics(
      inspectBuildStorageReservations({ cwd: report.mainRoot }),
    );
  } catch (error) {
    reservations = {
      active: [],
      invalidCount: 1,
      observationStatus: "incomplete",
      reservedBytes: null,
      error: error.message,
    };
  }

  if (json) {
    console.log(JSON.stringify(
      { ...publicDiskGcReport(report, reservations), buildHost: host.kind }, null, 2,
    ));
    return diskGcExitCode(report);
  }

  const reasons = new Map();
  for (const entry of report.skipped) {
    reasons.set(entry.reason, (reasons.get(entry.reason) ?? 0) + 1);
  }

  const scopeLabel =
    report.scope.kind === "worktree"
      ? report.scope.path
      : "all registered worktrees";
  console.log(`Scope              ${scopeLabel}`);
  console.log(`Repository         ${report.mainRoot}`);
  console.log(`Build host         ${HOST_LABELS[host.kind]}`);
  console.log(
    `Free space         ${formatBytes(report.availableBefore)}` +
      (report.unknownSpace ? " (could not be measured; nothing decided)" : "") +
      `  floor ${formatBytes(report.floorBytes)} / goal ${formatBytes(report.goalBytes)}`,
  );
  console.log(
    report.mode === "cache-only"
      ? `Compiler caches    ${formatBytes(report.totalCacheBytes)} (incremental, Rust archives, macOS debug objects)`
      : `Build outputs      ${formatBytes(report.totalCacheBytes)} of a ${formatBytes(report.cacheBudgetBytes)} budget`,
  );
  console.log(
    `Reclaimable        ${report.candidateCount} targets, ` +
      `${formatBytes(report.plan.selected.reduce((sum, entry) => sum + entry.bytes, 0))}`,
  );
  console.log(formatBuildStorageReservationDiagnostics(reservations));
  if (reasons.size > 0) {
    console.log(
      `Skipped            ${[...reasons]
        .map(([reason, count]) => `${reason} ${count}`)
        .join(", ")}`,
    );
  }

  if (statusOnly) {
    for (const entry of report.plan.selected.slice(0, 10)) {
      console.log(`  ${formatBytes(entry.bytes).padStart(10)}  ${entry.path}`);
    }
    return 0;
  }

  if (!report.applied) {
    console.log("");
    for (const entry of report.plan.selected) {
      console.log(`  would remove  ${formatBytes(entry.bytes).padStart(10)}  ${entry.path}`);
    }
    console.log(
      report.plan.selected.length === 0
        ? "\nNothing to reclaim."
        : `\nAdd --apply to remove them (${formatBytes(report.plan.freedBytes)}).`,
    );
    return 0;
  }

  console.log("");
  console.log(
    `Reclaimed          ${report.removed.length} targets, ${formatBytes(report.removedBytes)}`,
  );
  console.log(`Free space         ${formatBytes(report.availableAfter)}`);
  if (report.refused.length > 0) {
    console.error(`Refused or failed  ${report.refused.length}`);
    for (const entry of report.refused) {
      console.error(`  ${entry.path}: ${entry.detail ?? entry.reason}`);
    }
  }
  if (!report.satisfied) {
    console.error("Not finished       the goal was not reached, or some outputs could not be checked.");
  }
  return diskGcExitCode(report);
}

export function runDiskGcCli(
  arguments_,
  { enterBackground = enterBackgroundCpuPriority, execute = main } = {},
) {
  enterBackground();
  return execute(arguments_);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  process.exitCode = runDiskGcCli(process.argv.slice(2));
}
