/**
 * Shared single-owner contract for launch permission overrides, effective
 * approval modes, and their origin (`override`, `backend_default`, or
 * `backend_fallback`).
 *
 * Matches `ProviderLaunchDefaultsV1::resolve_permission_mode` and empty
 * document fingerprinting in `crates/dure-app/src/provider_launch_defaults.rs`.
 */

/** What `--permission-override` takes, each with the concrete permission mode
 * the backend records for it. */
export const PERMISSION_OVERRIDE_MODES = Object.freeze({
  require_approvals: "default",
  auto_edit: "auto_edit",
  bypass_approvals: "skip_permissions",
});

const EFFECTIVE_PERMISSION_MODES = Object.freeze([
  "default",
  "auto_edit",
  "skip_permissions",
]);

const PERMISSION_ORIGINS = Object.freeze([
  "override",
  "backend_default",
  "backend_fallback",
]);

/** SHA-256 fingerprint of `ProviderLaunchDefaultsV1::empty()`
 * (`sha256("dure.provider_launch_defaults/v1\0")`). */
export const EMPTY_PROVIDER_LAUNCH_DEFAULTS_FINGERPRINT =
  "sha256:df082dad0dcc771f997c943eba977734583be49c4019ba8fd6d0a5ea7994580c";

export const isPermissionOverride = (value) =>
  typeof value === "string" && Object.hasOwn(PERMISSION_OVERRIDE_MODES, value);

const isEffectivePermissionMode = (value) =>
  typeof value === "string" && EFFECTIVE_PERMISSION_MODES.includes(value);

const isPermissionOrigin = (value) =>
  typeof value === "string" && PERMISSION_ORIGINS.includes(value);

/** Whether `value` is a verified `{ mode, origin }` approval resolution. */
export const isResolvedPermission = (value) =>
  Boolean(
    value &&
      typeof value === "object" &&
      isEffectivePermissionMode(value.mode) &&
      (value.origin === null || isPermissionOrigin(value.origin)),
  );

/**
 * Resolve the effective approval mode and origin for a planned launch on a
 * backend, given the selected provider, optional per-run override (`"inherit"`,
 * `null`, or `undefined` means no override), and the target backend's saved
 * launch defaults document when loaded.
 *
 * Returns `null` when inherited and the target backend's defaults document is
 * unavailable or contains an unrecognized entry.
 */
export function resolvePlannedPermission({
  providerId,
  permissionOverride,
  defaultsDocument,
}) {
  if (isPermissionOverride(permissionOverride)) {
    return {
      mode: PERMISSION_OVERRIDE_MODES[permissionOverride],
      origin: "override",
    };
  }
  if (
    permissionOverride !== undefined &&
    permissionOverride !== null &&
    permissionOverride !== "inherit"
  ) {
    return null;
  }
  if (typeof providerId !== "string" || providerId.length === 0) return null;
  const defaults = defaultsDocument?.defaults;
  if (!defaults || typeof defaults !== "object" || Array.isArray(defaults)) {
    return null;
  }
  if (Object.hasOwn(defaults, providerId)) {
    const permissionMode = defaults[providerId]?.permissionMode;
    if (permissionMode === "bypass_approvals") {
      return { mode: "skip_permissions", origin: "backend_default" };
    }
    if (permissionMode === "require_approvals") {
      return { mode: "default", origin: "backend_default" };
    }
    return null;
  }
  return { mode: "default", origin: "backend_fallback" };
}

/**
 * Whether resolving the origin of a spawn plan's effective approval mode needs
 * the target backend's `provider_launch_defaults` document to tell a saved
 * `require_approvals` entry apart from the backend fallback.
 */
export function needsDefaultsDocumentForReceiptPermission(plan) {
  const request = plan?.request;
  const resolution = plan?.providerLaunchDefaults;
  return Boolean(
    request &&
      request.worktree?.kind !== "cloud" &&
      request.permissionMode === "default" &&
      resolution &&
      resolution.permissionOverride === null &&
      Number.isSafeInteger(resolution.revision) &&
      resolution.revision > 0 &&
      resolution.fingerprint !== EMPTY_PROVIDER_LAUNCH_DEFAULTS_FINGERPRINT,
  );
}

/**
 * Resolve the effective approval mode and its origin from a spawn receipt's
 * plan (and, when available, the target backend's `provider_launch_defaults`
 * document whose fingerprint matches the plan's resolution).
 *
 * Returns `null` for cloud runs or plans without a valid concrete launch
 * permission mode. When the origin cannot be proven (e.g. a legacy receipt
 * without `providerLaunchDefaults`, or a non-empty revision whose document has
 * since changed or could not be read), returns `{ mode, origin: null }`.
 */
export function resolveReceiptPermission(plan, defaultsDocument = null) {
  const request = plan?.request;
  if (!request || request.worktree?.kind === "cloud") return null;
  const mode = request.permissionMode;
  if (!isEffectivePermissionMode(mode)) return null;
  const resolution = plan.providerLaunchDefaults;
  if (!resolution || typeof resolution !== "object") {
    return { mode, origin: null };
  }
  if (isPermissionOverride(resolution.permissionOverride)) {
    return {
      mode,
      origin:
        PERMISSION_OVERRIDE_MODES[resolution.permissionOverride] === mode
          ? "override"
          : null,
    };
  }
  if (resolution.permissionOverride !== null) {
    return { mode, origin: null };
  }
  if (mode === "skip_permissions") {
    return { mode, origin: "backend_default" };
  }
  if (mode !== "default") {
    return { mode, origin: null };
  }
  if (
    resolution.revision === 0 ||
    resolution.fingerprint === EMPTY_PROVIDER_LAUNCH_DEFAULTS_FINGERPRINT
  ) {
    return { mode: "default", origin: "backend_fallback" };
  }
  const defaults = defaultsDocument?.defaults;
  if (
    typeof request.providerId === "string" &&
    request.providerId.length > 0 &&
    defaultsDocument &&
    defaultsDocument.fingerprint === resolution.fingerprint &&
    defaults &&
    typeof defaults === "object" &&
    !Array.isArray(defaults)
  ) {
    if (!Object.hasOwn(defaults, request.providerId)) {
      return { mode: "default", origin: "backend_fallback" };
    }
    return {
      mode: "default",
      origin:
        defaults[request.providerId]?.permissionMode === "require_approvals"
          ? "backend_default"
          : null,
    };
  }
  return { mode: "default", origin: null };
}
