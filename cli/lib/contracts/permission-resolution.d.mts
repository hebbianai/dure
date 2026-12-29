export type PermissionOverride =
  | "require_approvals"
  | "auto_edit"
  | "bypass_approvals";

export type EffectivePermissionMode =
  | "default"
  | "auto_edit"
  | "skip_permissions";

export type PermissionOrigin =
  | "override"
  | "backend_default"
  | "backend_fallback";

export interface ResolvedPermission {
  readonly mode: EffectivePermissionMode;
  readonly origin: PermissionOrigin | null;
}

export interface ExactResolvedPermission {
  readonly mode: EffectivePermissionMode;
  readonly origin: PermissionOrigin;
}

export interface ProviderLaunchDefaultsSnapshot {
  readonly fingerprint?: string;
  readonly defaults: Readonly<
    Record<
      string,
      { readonly permissionMode: "require_approvals" | "bypass_approvals" } | undefined
    >
  >;
}

export declare const PERMISSION_OVERRIDE_MODES: Readonly<
  Record<PermissionOverride, EffectivePermissionMode>
>;

export declare const EMPTY_PROVIDER_LAUNCH_DEFAULTS_FINGERPRINT: string;

export declare function isPermissionOverride(
  value: unknown,
): value is PermissionOverride;

export declare function isResolvedPermission(
  value: unknown,
): value is ResolvedPermission;

export declare function resolvePlannedPermission(input: {
  readonly providerId: string;
  readonly permissionOverride?: PermissionOverride | "inherit" | null;
  readonly defaultsDocument?: ProviderLaunchDefaultsSnapshot | null;
}): ExactResolvedPermission | null;

export declare function needsDefaultsDocumentForReceiptPermission(
  plan: unknown,
): boolean;

export declare function resolveReceiptPermission(
  plan: unknown,
  defaultsDocument?: ProviderLaunchDefaultsSnapshot | null,
): ResolvedPermission | null;
