import {
  isResolvedPermission,
  needsDefaultsDocumentForReceiptPermission,
  resolveReceiptPermission,
} from "./contracts/permission-resolution.mjs";
import { collectProviderLaunchDefaults } from "./provider-launch-defaults.mjs";

const DEFAULTS_CAPABILITY = "provider_launch_defaults.get";
const MAX_DEFAULTS_READ_DEADLINE_MS = 2_500;

/**
 * Resolve the effective approval mode and origin for a spawn receipt, reading
 * the target backend's `provider_launch_defaults` only when a non-empty
 * defaults revision makes `default` ambiguous between a saved choice and the
 * backend fallback. Best-effort and bounded: a read failure or timeout never
 * fails the Run.
 */
export async function resolveSpawnReportPermission({
  receipt,
  backend,
  requestBackend,
  deadlineMs,
  resolveOrigin = true,
}) {
  const plan = receipt?.plan;
  if (!plan) return null;
  let defaultsDocument = null;
  if (
    resolveOrigin &&
    needsDefaultsDocumentForReceiptPermission(plan) &&
    backend?.profile?.expected?.capabilities?.includes(DEFAULTS_CAPABILITY)
  ) {
    const readDeadlineMs = Math.min(
      deadlineMs ?? backend.profile.deadlineMs ?? MAX_DEFAULTS_READ_DEADLINE_MS,
      MAX_DEFAULTS_READ_DEADLINE_MS,
    );
    const boundedBackend = {
      ...backend,
      profile: { ...backend.profile, deadlineMs: readDeadlineMs },
    };
    try {
      const defaults = await collectProviderLaunchDefaults({
        action: "get",
        backend: boundedBackend,
        requestBackend,
      });
      if (defaults?.complete && defaults.document) {
        defaultsDocument = defaults.document;
      }
    } catch {
      // Fall back to origin: null rather than failing the Run receipt.
    }
  }
  return resolveReceiptPermission(plan, defaultsDocument);
}

/** Read a verified `{ mode, origin }` from a report, falling back to its plan. */
export function reportReceiptPermission(report) {
  const plan = report?.receipt?.plan;
  if (
    plan &&
    plan.request?.worktree?.kind !== "cloud" &&
    isResolvedPermission(report?.permission) &&
    report.permission.mode === plan.request?.permissionMode
  ) {
    return report.permission;
  }
  return resolveReceiptPermission(plan);
}
