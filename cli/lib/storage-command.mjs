import {
  backendTransportErrorReport,
  performBackendProfileRequest,
} from "./backend-transport.mjs";

const STORAGE_CAPABILITY = "storage.v1";
/** Measuring every checkout reads every file of its build output; the backend
 * allows these requests its long response deadline. */
const STORAGE_DEADLINE_MS = 180_000;
/** Worktrees removed per request, the backend's own bound. */
const RECLAIM_BATCH = 256;
const LARGEST_ROWS = 10;

const STORAGE_HELP = `dure storage — free space and build output on the backend's host (Beta)

  dure storage [--project ID] [--all] [--backend ID] [--json]
  dure storage reclaim [--project ID] [--yes] [--backend ID] [--json]

dure storage shows the free space of the volumes holding the backend's
registered projects and, for each repository, the build output (target
folders) of its main checkout and every linked worktree, largest first.
--all lists every worktree. Measuring reads those folders, so it can take a
while on a large host; nothing is measured in the background.

A worktree Dure created for a Run is reclaimable when no session uses it, it
has no uncommitted or untracked changes, Git has not locked it, and its commits
are on a branch. "merged" means everything its branch changed is already on
the default branch. dure storage reclaim lists the reclaimable worktrees; with
--yes it removes them with git worktree remove, checking each one again first.
Branches and commits are kept, so a worktree can be created again. Worktrees
Dure did not create are never removed.

Exit status: 0 done, 1 a removal failed, 2 the request was refused.`;

const HOLD_LABELS = {
  in_use: "in use",
  locked: "locked",
  dirty: "uncommitted changes",
  detached_unreachable: "commits on no branch",
  unavailable: "could not check",
};

const REASON_LABELS = { merged: "merged", no_session: "no session" };

function usage(message) {
  return new Error(`${message}\n\n${STORAGE_HELP}`);
}

export function parseStorageCommand(args) {
  const action = args[0] === "reclaim" ? "reclaim" : "inspect";
  const list = action === "reclaim" ? args.slice(1) : args;
  const flags = action === "reclaim" ? ["--yes", "--json"] : ["--all", "--json"];
  const options = {};
  for (let index = 0; index < list.length; index += 1) {
    const argument = list[index];
    if (["--help", "-h", "help"].includes(argument)) return { action: "help" };
    if (argument === "--project" || argument === "--backend") {
      const value = list[index + 1];
      if (value === undefined || value.startsWith("--")) {
        throw usage(`${argument} needs a value.`);
      }
      const key = argument.slice(2);
      if (Object.hasOwn(options, key)) throw usage(`${argument} was given twice.`);
      options[key] = value;
      index += 1;
    } else if (flags.includes(argument)) {
      options[argument.slice(2)] = true;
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

function checkoutState(checkout) {
  if (checkout.main) return "";
  if (!checkout.reclaim) return "not created by Dure";
  if (checkout.reclaim.hold) return HOLD_LABELS[checkout.reclaim.hold] ?? checkout.reclaim.hold;
  return `reclaimable · ${REASON_LABELS[checkout.reclaimReason] ?? "no session"}`;
}

function isReclaimable(checkout) {
  return Boolean(checkout.reclaim) && checkout.reclaim.hold === null;
}

function sum(values) {
  return values.reduce((total, value) => total + value, 0);
}

/** Every reclaimable worktree, with the project to reclaim it through. */
function reclaimableWorktrees(result) {
  return result.repositories.flatMap((repository) =>
    repository.storage
      ? repository.storage.checkouts.filter(isReclaimable).map((checkout) => ({
          projectId: repository.projects[0].id,
          label: checkoutLabel(repository.storage, checkout),
          checkout,
        }))
      : [],
  );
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

function repositoryLines(repository, { all }) {
  const lines = [projectNames(repository)];
  if (!repository.storage) {
    lines.push(`  Not measured: ${repository.error.message} (${repository.error.code})`);
    return lines;
  }
  const { storage } = repository;
  lines.push(`  ${storage.repositoryPath}`);
  const building = storage.checkouts.filter((checkout) => checkout.buildOutputBytes > 0);
  lines.push(
    `  Build output ${formatBytes(sum(building.map((checkout) => checkout.buildOutputBytes)))} ` +
      `in ${building.length} of ${storage.checkouts.length} checkouts`,
  );
  const ordered = [...(all ? storage.checkouts : building)].sort(
    (left, right) => right.buildOutputBytes - left.buildOutputBytes,
  );
  const shown = all ? ordered : ordered.slice(0, LARGEST_ROWS);
  const labels = shown.map((checkout) => checkoutLabel(storage, checkout));
  const width = Math.max(0, ...labels.map((label) => label.length));
  shown.forEach((checkout, index) => {
    const state = checkoutState(checkout);
    lines.push(
      `    ${formatBytes(checkout.buildOutputBytes).padStart(9)}  ${
        state ? labels[index].padEnd(width) : labels[index]
      }${state ? `  ${state}` : ""}`,
    );
  });
  if (ordered.length > shown.length) {
    lines.push(`    … ${ordered.length - shown.length} more with build output (--all lists every worktree)`);
  }
  const reclaimable = storage.checkouts.filter(isReclaimable);
  if (reclaimable.length > 0) {
    lines.push(
      `  Reclaimable ${reclaimable.length} worktree${reclaimable.length === 1 ? "" : "s"}, ` +
        formatBytes(sum(reclaimable.map((checkout) => checkout.reclaim.sizeBytes ?? 0))),
    );
  }
  return lines;
}

export function formatStorage(result, { all = false } = {}) {
  if (result.repositories.length === 0) {
    return "No projects are registered on this backend.";
  }
  const lines = [...volumeLines(result)];
  for (const repository of result.repositories) {
    lines.push("", ...repositoryLines(repository, { all }));
  }
  if (reclaimableWorktrees(result).length > 0) {
    lines.push("", "Remove the reclaimable worktrees: dure storage reclaim --yes (branches are kept)");
  }
  return lines.join("\n");
}

function formatReclaimPlan(rows) {
  if (rows.length === 0) return "Nothing to reclaim.";
  const total = sum(rows.map((row) => row.checkout.reclaim.sizeBytes ?? 0));
  const width = Math.max(...rows.map((row) => row.label.length));
  return [
    `Reclaimable ${rows.length} worktree${rows.length === 1 ? "" : "s"}, ${formatBytes(total)}`,
    ...rows.map(
      (row) =>
        `  ${formatBytes(row.checkout.reclaim.sizeBytes ?? 0).padStart(9)}  ${row.label.padEnd(width)}  ` +
        (REASON_LABELS[row.checkout.reclaimReason] ?? "no session"),
    ),
    "",
    "Remove them with dure storage reclaim --yes. Branches and commits are kept.",
  ].join("\n");
}

function formatReclaimResults(results) {
  const removed = results.filter((result) => result.outcome.outcome === "removed");
  const lines = [
    `Removed ${removed.length} worktree${removed.length === 1 ? "" : "s"}, freed ` +
      formatBytes(sum(removed.map((result) => result.outcome.freedBytes))),
  ];
  for (const result of results) {
    if (result.outcome.outcome === "kept") {
      lines.push(`  kept ${result.label}: ${HOLD_LABELS[result.outcome.hold] ?? result.outcome.hold}`);
    } else if (result.outcome.outcome === "failed") {
      lines.push(`  failed ${result.label}: ${result.outcome.message} (${result.outcome.code})`);
    }
  }
  return lines.join("\n");
}

function errorText(report, action) {
  const { code, remoteCode, message, capability } = report.error;
  if (
    code === "backend_transport_capability_missing" ||
    code === "backend_transport_profile_capability_missing"
  ) {
    return `This backend cannot report storage (${capability ?? STORAGE_CAPABILITY}). Update Dure on the backend host, then run dure backend activate there.`;
  }
  if ((remoteCode ?? code) === "backend_project_not_found") {
    return "No project with that ID is registered on this backend. dure storage lists the registered projects.";
  }
  return `Could not ${action}: ${message} (${remoteCode ?? code}).`;
}

/** Runs `dure storage` or `dure storage reclaim` and returns the exit status. */
export async function runStorageCommand(
  args,
  {
    resolveBackend,
    requestBackend = performBackendProfileRequest,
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
  let step = "measure storage";
  try {
    backend = await resolveBackend({
      backend: parsed.backend,
      backendSpecified: parsed.backend !== undefined,
    });
    if (backend.error) throw backend.error;
    const request = async (operation, body) =>
      (
        await requestBackend(
          backend.profile,
          { operation, body, requiredCapabilities: [STORAGE_CAPABILITY] },
          { ...backend.transportOptions, deadlineMs: STORAGE_DEADLINE_MS },
        )
      ).result;
    const inspected = await request("storage.inspect", {
      schemaVersion: 1,
      ...(parsed.project ? { projectId: parsed.project } : {}),
    });
    if (parsed.action === "inspect") {
      output(parsed.json ? JSON.stringify(inspected) : formatStorage(inspected, parsed));
      return 0;
    }
    const rows = reclaimableWorktrees(inspected);
    if (!parsed.yes || rows.length === 0) {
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
            })
          : formatReclaimPlan(rows),
      );
      return 0;
    }
    step = "remove worktrees";
    const results = [];
    const byProject = new Map();
    for (const row of rows) {
      byProject.set(row.projectId, [...(byProject.get(row.projectId) ?? []), row]);
    }
    for (const [projectId, projectRows] of byProject) {
      for (let start = 0; start < projectRows.length; start += RECLAIM_BATCH) {
        const batch = projectRows.slice(start, start + RECLAIM_BATCH);
        const { outcomes } = await request("storage.reclaim", {
          schemaVersion: 1,
          projectId,
          instances: batch.map((row) => row.checkout.reclaim.instance),
        });
        batch.forEach((row, index) => results.push({ ...row, outcome: outcomes[index] }));
      }
    }
    output(
      parsed.json
        ? JSON.stringify({
            schemaVersion: 1,
            results: results.map(({ projectId, checkout, outcome }) => ({
              projectId,
              path: checkout.path,
              ...outcome,
            })),
          })
        : formatReclaimResults(results),
    );
    return results.some((result) => result.outcome.outcome === "failed") ? 1 : 0;
  } catch (error) {
    const report = backendTransportErrorReport(error, backend?.profile);
    if (parsed.json) output(JSON.stringify(report));
    else errorOutput(errorText(report, step));
    return 2;
  }
}
