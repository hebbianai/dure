import {
  isResolvedPermission,
  needsDefaultsDocumentForReceiptPermission,
  resolveReceiptPermission,
} from "./contracts/permission-resolution.mjs";
import { collectProviderLaunchDefaults } from "./provider-launch-defaults.mjs";

const DEFAULTS_CAPABILITY = "provider_launch_defaults.get";

/**
 * Resolve the effective approval mode and origin for a spawn receipt, reading
 * the target backend's `provider_launch_defaults` only when a non-empty
 * defaults revision makes `default` ambiguous between a saved choice and the
 * backend fallback. Best-effort: a read failure never fails the Run.
 */
export async function resolveSpawnReportPermission({
  receipt,
  backend,
  requestBackend,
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
    try {
      const defaults = await collectProviderLaunchDefaults({
        action: "get",
        backend,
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
  if (isResolvedPermission(report?.permission)) return report.permission;
  return resolveReceiptPermission(report?.receipt?.plan);
}
