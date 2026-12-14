import type { DureBackendIdentity } from "@/lib/ipc/dureBackend";

export type ProviderLaunchPermissionModeV1 =
	| "require_approvals"
	| "bypass_approvals";

/** Version 2 entries also carry the provider features a launch turns on.
 * A backend that predates them reads and writes version 1, which keeps
 * whatever features are stored. */
export type ProviderLaunchDefaultsSchemaVersion = 1 | 2;

export interface ProviderLaunchDefaultV1 {
	permissionMode: ProviderLaunchPermissionModeV1;
	/** Absent when no feature is on. */
	features?: string[];
}

export interface ProviderLaunchDefaultsDocumentV1 {
	schemaVersion: ProviderLaunchDefaultsSchemaVersion;
	revision: number;
	defaults: Record<string, ProviderLaunchDefaultV1>;
	fingerprint: string;
}

export interface ProviderLaunchDefaultsProjectionV1 {
	backend: DureBackendIdentity;
	document: ProviderLaunchDefaultsDocumentV1;
	/** The version the backend answered in: 2 once it stores launch features. */
	readerVersion: ProviderLaunchDefaultsSchemaVersion;
}

export type ProviderLaunchDefaultsPutDispositionV1 =
	| "created"
	| "updated"
	| "preserved_existing";

export interface ProviderLaunchDefaultsPutReceiptV1 {
	schemaVersion: ProviderLaunchDefaultsSchemaVersion;
	idempotencyKey: string;
	expectedRevision: number;
	disposition: ProviderLaunchDefaultsPutDispositionV1;
	document: ProviderLaunchDefaultsDocumentV1;
	updatedAtMs: number;
}

export interface ProviderLaunchDefaultsTransport {
	get(): Promise<ProviderLaunchDefaultsProjectionV1>;
	put(request: {
		/** The version the writer read in. A version 1 write keeps features. */
		schemaVersion: ProviderLaunchDefaultsSchemaVersion;
		idempotencyKey: string;
		expectedRevision: number;
		defaults: ProviderLaunchDefaultsDocumentV1["defaults"];
	}): Promise<{
		backend: DureBackendIdentity;
		receipt: ProviderLaunchDefaultsPutReceiptV1;
	}>;
}
