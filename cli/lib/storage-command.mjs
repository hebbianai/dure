import { backendRequestErrorReport } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";

const STORAGE_CAPABILITY = "storage.v1";
/** Measuring every checkout reads every file of its build output; the backend
 * allows these requests its long response deadline. */
const STORAGE_DEADLINE_MS = 180_000;
/** A host with hundreds of worktrees answers with more than the default
 * 256 KiB; the backend caps its own responses here too. */
const MAX_RESPONSE_BYTES = 2 * 1024 * 1024;
const LARGEST_ROWS = 10;

const STORAGE_HELP = `dure storage — free space and build output on the backend's host (Beta)

  dure storage [--project ID] [--all] [--backend ID] [--json]
  dure storage reclaim [--project ID] [--yes] [--backend ID] [--json]

dure storage shows the free space of the volumes holding the backend's
registered projects and, for each repository, the build output (target
folders) of its main checkout and every linked worktree, largest first.
--all lists every worktree. Measuring reads those folders, so it can take a
while on a large host; nothing is measured in the background.

A worktree in use names the agents that hold it and counts other holders, such as
an open shell. A stopped agent holds its worktree until it is removed; when only
stopped agents hold one, the command that removes them is shown.

A worktree Dure created for a Run is reclaimable when no session uses it, it
has no uncommitted or untracked changes, Git has not locked it, its commits are
on a branch, and no other worktree, clone or registered project lies inside it. "merged" means everything its branch changed is already on
the default branch. dure storage reclaim lists the reclaimable worktrees; with
--yes it removes them with git worktree remove, checking each one again first.
Branches and commits are kept, so a worktree can be created again. Worktrees
Dure did not create are never removed.

Worktrees are removed one at a time and each result is shown as it comes.
Exit status: 0 done, 1 a removal failed or was cut off, 2 refused before
anything was removed.`;

const HOLD_LABELS = {
  in_use: "in use",
  locked: "locked",
  contains_checkout: "holds another checkout",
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

/** Why a worktree stays. One in use says who holds it. `heldBy` is absent when
 * the backend predates it or knows no Agent there. */
function holdLabel({ hold, heldBy }) {
  const label = HOLD_LABELS[hold] ?? hold;
  if (!heldBy) return label;
  const names = heldBy.agents.map(({ name, stopped }) => (stopped ? `${name} (stopped)` : name));
  return `${label} by ${[...names, ...(heldBy.more > 0 ? [`${heldBy.more} more`] : [])].join(", ")}`;
}

/** What frees a worktree that only stopped Agents hold: the command that
 * removes each by its exact ID on this backend. A name never decides a removal,
 * which is permanent: the app could take it for another Agent. */
function releaseCommands({ heldBy }, backendId) {
  if (!heldBy || heldBy.more > 0 || !heldBy.agents.every(({ stopped }) => stopped)) return [];
  return heldBy.agents.map(({ agentId }) => dureCommandLine(["remove", agentId, "--backend", backendId]));
}

function checkoutState(checkout, backendId) {
  if (checkout.main) return "";
  if (!checkout.reclaim) return "not created by Dure";
  if (checkout.reclaim.hold) {
    const [first, ...others] = releaseCommands(checkout.reclaim, backendId);
    if (!first) return holdLabel(checkout.reclaim);
    return `${holdLabel(checkout.reclaim)}; ${others.length === 0 ? `remove it with ${first}`
      : `remove them with ${[first, ...others].join(", ")}`}`;
  }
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

function repositoryLines(repository, { all, backendId }) {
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
    const state = checkoutState(checkout, backendId);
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

/** `backendId` is the backend that answered, for the commands printed. */
export function formatStorage(result, { all = false, backendId } = {}) {
  if (result.repositories.length === 0) {
    return "No projects are registered on this backend.";
  }
  const lines = [...volumeLines(result)];
  for (const repository of result.repositories) {
    lines.push("", ...repositoryLines(repository, { all, backendId }));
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

function outcomeLine(row, outcome) {
  switch (outcome.outcome) {
    case "removed":
      return `  removed ${row.label} (${formatBytes(outcome.freedBytes)})`;
    case "kept":
      return `  kept ${row.label}: ${HOLD_LABELS[outcome.hold] ?? outcome.hold}`;
    default:
      return `  failed ${row.label}: ${outcome.message} (${outcome.code})`;
  }
}

function removalSummary(results) {
  const removed = results.filter((result) => result.outcome.outcome === "removed");
  return (
    `Removed ${removed.length} worktree${removed.length === 1 ? "" : "s"}, freed ` +
    formatBytes(sum(removed.map((result) => result.outcome.freedBytes)))
  );
}

function resultRecord({ projectId, checkout, outcome }) {
  return { projectId, path: checkout.path, ...outcome };
}

/** Removes the offered worktrees one request at a time, reporting each as it
 * returns, so a request cut off by its deadline loses no earlier result. */
async function removeWorktrees(rows, request, { json, output, errorOutput, profile }) {
  const results = [];
  if (!json) output(`Removing ${rows.length} worktree${rows.length === 1 ? "" : "s"}, one at a time:`);
  for (const row of rows) {
    let outcome;
    try {
      const response = await request("storage.reclaim", {
        schemaVersion: 1,
        projectId: row.projectId,
        instances: [row.checkout.reclaim.instance],
      });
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
      if (json) {
        output(
          JSON.stringify({
            schemaVersion: 1,
            results: results.map(resultRecord),
            ...(refused ? {} : { unknown: { projectId: row.projectId, path: row.checkout.path } }),
            error: report.error,
          }),
        );
      } else {
        if (!refused) {
          output(`  unknown ${row.label}: it may have been removed; check with dure storage`);
        }
        output(removalSummary(results));
        errorOutput(errorText(report, "remove worktrees", profile));
      }
      return results.length === 0 && refused ? 2 : 1;
    }
    const result = { ...row, outcome };
    results.push(result);
    if (!json) output(outcomeLine(row, result.outcome));
  }
  output(
    json
      ? JSON.stringify({ schemaVersion: 1, results: results.map(resultRecord) })
      : removalSummary(results),
  );
  return results.some((result) => result.outcome.outcome === "failed") ? 1 : 0;
}

function errorText(report, action, profile) {
  const { code, remoteCode, message, capability } = report.error;
  if (
    code === "backend_transport_capability_missing" ||
    code === "backend_transport_profile_capability_missing"
  ) {
    return `This backend cannot report storage (${capability ?? STORAGE_CAPABILITY}). ${backendUpdateAdvice(profile)}.`;
  }
  if ((remoteCode ?? code) === "storage_busy") {
    return "Another storage scan is running on this backend; try again shortly.";
  }
  if (code === "backend_transport_output_limit") {
    return "The storage report is larger than the CLI reads at once (2 MiB). Narrow it with --project ID.";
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
          {
            ...backend.transportOptions,
            deadlineMs: STORAGE_DEADLINE_MS,
            maxResponseBytes: MAX_RESPONSE_BYTES,
          },
        )
      ).result;
    const inspected = await request("storage.inspect", {
      schemaVersion: 1,
      ...(parsed.project ? { projectId: parsed.project } : {}),
    });
    if (parsed.action === "inspect") {
      output(parsed.json ? JSON.stringify(inspected) : formatStorage(inspected, { ...parsed, backendId: backend.profile.id }));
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
    return await removeWorktrees(rows, request, {
      json: parsed.json,
      output,
      errorOutput,
      profile: backend.profile,
    });
  } catch (error) {
    const report = backendRequestErrorReport(error, backend?.profile);
    if (parsed.json) output(JSON.stringify(report));
    else errorOutput(errorText(report, "measure storage", backend?.profile));
    return 2;
  }
}
