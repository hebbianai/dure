import { LocalBackendError } from "./local-backend-error.mjs";

const API_VERSION = "dure.backend-reconcile/v1";

function reconciliationReceipt(selection) {
  return {
    schemaVersion: 1,
    apiVersion: API_VERSION,
    kind: "dure.backend.reconcile",
    status: selection.managedLocal ? "ready" : "external",
    profile: {
      id: selection.profile.id,
      source: selection.source,
      transportKind: selection.profile.transport.kind,
      ...(selection.managedLocal
        ? { managedAuthority: selection.profile }
        : {}),
    },
    authority: {
      backendId: selection.profile.expected.backendId,
      generation: selection.profile.expected.generation,
    },
  };
}

function reconciliationError(error) {
  return {
    schemaVersion: 1,
    apiVersion: API_VERSION,
    kind: "dure.backend.reconcile_error",
    error: {
      code:
        typeof error?.code === "string"
          ? error.code
          : "backend_reconcile_failed",
      message: error instanceof Error ? error.message : String(error),
      ...(error instanceof LocalBackendError && error.reason ? { reason: error.reason } : {}),
    },
  };
}

/**
 * What `dure backend reconcile|activate` asks for: the profile it names and
 * the activation, null for a reconcile. `activate` puts this CLI's bundle in
 * place of the running backend, but not in place of a newer release unless
 * `--allow-downgrade` says so. Either is done only once that backend takes
 * changes. `refuse` is called when the options don't fit.
 */
export function backendReconcileRequest(subcommand, opts, refuse) {
  const activation = subcommand === "activate"
    ? { allowDowngrade: opts.rest[1] === "--allow-downgrade" }
    : null;
  if (
    opts.rest.length !== (activation?.allowDowngrade ? 2 : 1) ||
    (opts.backendSpecified && !opts.backend) ||
    opts.timeoutMs !== undefined ||
    opts.probeBudgetMs !== undefined
  ) {
    refuse();
  }
  return { explicitId: opts.backendSpecified ? opts.backend : undefined, activation, takesChanges: true };
}

export async function runBackendReconcileFromCli({
  explicitId,
  json,
  prepareBackendProfile,
  stdout = process.stdout,
  stderr = process.stderr,
}) {
  try {
    const report = reconciliationReceipt(
      await prepareBackendProfile(explicitId),
    );
    stdout.write(
      json
        ? `${JSON.stringify(report)}\n`
        : `Backend ${report.profile.id} is ${report.status} (${report.authority.generation}).\n`,
    );
    return 0;
  } catch (error) {
    const report = reconciliationError(error);
    if (json) {
      stderr.write(`${JSON.stringify(report)}\n`);
    } else {
      stderr.write(`\x1b[31m${report.error.code}: ${report.error.message}\x1b[0m\n`);
    }
    return 2;
  }
}
