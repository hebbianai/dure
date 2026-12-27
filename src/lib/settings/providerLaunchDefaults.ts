import { sha256Hex } from "@/lib/platform/sha256";
import {
	createDureBackendRequester,
	DureBackendAuthorityFence,
	type DureBackendIdentity,
	type DureBackendInvoke,
	dureBackendCapabilityMissing,
	resolveSelectedDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackend";
import { asRecord as record } from "@/lib/payloadGuards";
import type {
	ProviderLaunchDefaultsDocumentV1,
	ProviderLaunchDefaultsProjectionV1,
	ProviderLaunchDefaultsPutDispositionV1,
	ProviderLaunchDefaultsPutReceiptV1,
	ProviderLaunchDefaultsSchemaVersion,
	ProviderLaunchDefaultsTransport,
	ProviderLaunchDefaultV1,
	ProviderLaunchPermissionModeV1,
} from "@/lib/settings/providerLaunchDefaultsContract";
import { useStore } from "@/store";
import type { Provider } from "@/types";

export type {
	ProviderLaunchDefaultsDocumentV1,
	ProviderLaunchDefaultsProjectionV1,
	ProviderLaunchDefaultsTransport,
} from "@/lib/settings/providerLaunchDefaultsContract";

const SHA256 = /^sha256:[a-f0-9]{64}$/;
const TOKEN = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,159}$/;
const PROVIDER_ID = /^[a-z][a-z0-9]*(?:[._-][a-z0-9]+)*$/;
const FEATURE_ID = /^[a-z][a-z0-9_]{0,63}$/;
const MAX_FEATURES = 16;
/** What a backend declares once its launch defaults carry launch features
 * (version 2). The app refuses a version 2 request to a backend without it. */
const PROVIDER_LAUNCH_FEATURES_CAPABILITY =
	"provider_launch_defaults.features.v1";

class ProviderLaunchDefaultsError extends Error {
	constructor(
		readonly code: string,
		message: string,
		readonly cause?: unknown,
	) {
		super(message);
		this.name = "ProviderLaunchDefaultsError";
	}
}

function onlyKeys(
	value: Record<string, unknown>,
	keys: readonly string[],
): boolean {
	const actual = Object.keys(value).sort();
	const expected = [...keys].sort();
	return (
		actual.length === expected.length &&
		actual.every((key, index) => key === expected[index])
	);
}

function safeRevision(value: unknown): value is number {
	return Number.isSafeInteger(value) && Number(value) >= 0;
}

function sameFeatures(left: ProviderLaunchDefaultV1 | undefined, right: ProviderLaunchDefaultV1 | undefined): boolean {
	const leftFeatures = [...(left?.features ?? [])].sort();
	const rightFeatures = [...(right?.features ?? [])].sort();
	return (
		leftFeatures.length === rightFeatures.length &&
		leftFeatures.every((feature, index) => feature === rightFeatures[index])
	);
}

function sameDefaults(
	left: ProviderLaunchDefaultsDocumentV1["defaults"],
	right: ProviderLaunchDefaultsDocumentV1["defaults"],
): boolean {
	const leftProviders = Object.keys(left).sort();
	const rightProviders = Object.keys(right).sort();
	return (
		leftProviders.length === rightProviders.length &&
		leftProviders.every(
			(providerId, index) =>
				providerId === rightProviders[index] &&
				left[providerId]?.permissionMode === right[providerId]?.permissionMode &&
				sameFeatures(left[providerId], right[providerId]),
		)
	);
}

function schemaVersion(value: unknown): value is ProviderLaunchDefaultsSchemaVersion {
	return value === 1 || value === 2;
}

/** A version 2 entry's features: unique bounded names. Version 1 has none. */
function parseFeatures(
	value: unknown,
	documentVersion: ProviderLaunchDefaultsSchemaVersion,
): string[] | null {
	if (value === undefined) return [];
	if (
		documentVersion < 2 ||
		!Array.isArray(value) ||
		value.length === 0 ||
		value.length > MAX_FEATURES ||
		new Set(value).size !== value.length ||
		!value.every((feature) => typeof feature === "string" && FEATURE_ID.test(feature))
	) {
		return null;
	}
	return value as string[];
}

function parseDocument(value: unknown): ProviderLaunchDefaultsDocumentV1 {
	const document = record(value);
	const defaults = record(document?.defaults);
	if (
		!document ||
		!defaults ||
		!onlyKeys(document, [
			"schemaVersion",
			"revision",
			"defaults",
			"fingerprint",
		]) ||
		!schemaVersion(document.schemaVersion) ||
		!safeRevision(document.revision) ||
		!SHA256.test(String(document.fingerprint ?? ""))
	) {
		throw new ProviderLaunchDefaultsError(
			"provider_launch_defaults_malformed",
			"Dure backend returned a malformed provider launch defaults document.",
		);
	}
	const parsedDefaults: ProviderLaunchDefaultsDocumentV1["defaults"] = {};
	if (Object.keys(defaults).length > 64) {
		throw new ProviderLaunchDefaultsError(
			"provider_launch_defaults_malformed",
			"Dure backend returned too many provider launch defaults.",
		);
	}
	const documentVersion = document.schemaVersion;
	for (const [providerId, rawEntry] of Object.entries(defaults)) {
		const entry = record(rawEntry);
		const features = parseFeatures(entry?.features, documentVersion);
		if (
			providerId.length > 128 ||
			!PROVIDER_ID.test(providerId) ||
			!entry ||
			!onlyKeys(
				entry,
				entry.features === undefined
					? ["permissionMode"]
					: ["permissionMode", "features"],
			) ||
			!["require_approvals", "bypass_approvals"].includes(
				String(entry.permissionMode),
			) ||
			!features
		) {
			throw new ProviderLaunchDefaultsError(
				"provider_launch_defaults_malformed",
				"Dure backend returned a malformed provider launch default.",
			);
		}
		parsedDefaults[providerId] = {
			permissionMode: entry.permissionMode as ProviderLaunchPermissionModeV1,
			...(features.length > 0 ? { features } : {}),
		};
	}
	return {
		schemaVersion: documentVersion,
		revision: document.revision,
		defaults: parsedDefaults,
		fingerprint: document.fingerprint as string,
	};
}

function invalidResponse(): ProviderLaunchDefaultsError {
	return new ProviderLaunchDefaultsError(
		"provider_launch_defaults_response_invalid",
		"Dure backend returned an invalid provider launch defaults response.",
	);
}

function parseReceipt(
	value: unknown,
	expected: {
		schemaVersion: ProviderLaunchDefaultsSchemaVersion;
		idempotencyKey: string;
		expectedRevision: number;
		defaults: ProviderLaunchDefaultsDocumentV1["defaults"];
	},
): ProviderLaunchDefaultsPutReceiptV1 {
	const receipt = record(value);
	if (
		!receipt ||
		!onlyKeys(receipt, [
			"schemaVersion",
			"idempotencyKey",
			"expectedRevision",
			"disposition",
			"document",
			"updatedAtMs",
		]) ||
		receipt.schemaVersion !== expected.schemaVersion ||
		receipt.idempotencyKey !== expected.idempotencyKey ||
		receipt.expectedRevision !== expected.expectedRevision ||
		!["created", "updated", "preserved_existing"].includes(
			String(receipt.disposition),
		) ||
		!Number.isSafeInteger(receipt.updatedAtMs) ||
		Number(receipt.updatedAtMs) < 0
	) {
		throw invalidResponse();
	}
	const document = parseDocument(receipt.document);
	if (document.schemaVersion > expected.schemaVersion) throw invalidResponse();
	const revisionMatches =
		(receipt.disposition === "created" &&
			receipt.expectedRevision === 0 &&
			document.revision === 1) ||
		(receipt.disposition === "updated" &&
			document.revision === Number(receipt.expectedRevision) + 1) ||
		(receipt.disposition === "preserved_existing" &&
			receipt.expectedRevision === 0 &&
			document.revision > 0);
	const exactWrite =
		receipt.disposition === "created" || receipt.disposition === "updated";
	if (
		!revisionMatches ||
		(exactWrite && !sameDefaults(document.defaults, expected.defaults))
	) {
		throw invalidResponse();
	}
	return {
		schemaVersion: expected.schemaVersion,
		idempotencyKey: receipt.idempotencyKey,
		expectedRevision: receipt.expectedRevision,
		disposition: receipt.disposition as ProviderLaunchDefaultsPutDispositionV1,
		document,
		updatedAtMs: receipt.updatedAtMs as number,
	};
}

function asTypedFailure(error: unknown): ProviderLaunchDefaultsError {
	if (error instanceof ProviderLaunchDefaultsError) return error;
	const candidate = record(error);
	return new ProviderLaunchDefaultsError(
		typeof candidate?.code === "string"
			? candidate.code
			: "provider_launch_defaults_unavailable",
		"Dure provider launch defaults are unavailable.",
		error,
	);
}

export function createProviderLaunchDefaultsTransport(options?: {
	profileId?: string;
	invokeCommand?: DureBackendInvoke;
	expectedBackend?: DureBackendIdentity;
}): ProviderLaunchDefaultsTransport {
	const profileId = options?.profileId ?? "local";
	const backendAuthority = new DureBackendAuthorityFence();
	const backendRequest = createDureBackendRequester({
		profileId,
		invokeCommand: options?.invokeCommand,
		invalidResponseCode: "provider_launch_defaults_response_invalid",
		invalidResponseMessage:
			"Dure backend returned an invalid provider launch defaults response.",
		backendChangedCode: "provider_launch_defaults_backend_changed",
		backendChangedMessage:
			"Dure backend changed while provider launch defaults were being updated.",
		requestFailedCode: "provider_launch_defaults_transport_failed",
		requestFailedMessage:
			"The provider launch defaults request could not reach the Dure backend.",
		authority: backendAuthority,
	});
	const assertExpectedBackend = (backend: DureBackendIdentity) => {
		if (
			options?.expectedBackend &&
			(options.expectedBackend.id !== backend.id ||
				options.expectedBackend.generation !== backend.generation)
		) {
			throw new ProviderLaunchDefaultsError(
				"provider_launch_defaults_backend_changed",
				"Dure backend changed while provider launch defaults were being updated.",
			);
		}
	};
	const read = async (readerVersion: ProviderLaunchDefaultsSchemaVersion) => {
		const response = await backendRequest(
			"provider_launch_defaults.get",
			{ schemaVersion: readerVersion },
			{ kind: "complete_selected_snapshot" },
		);
		if (
			!onlyKeys(response.result, ["schemaVersion", "document"]) ||
			response.result.schemaVersion !== 1
		) {
			throw invalidResponse();
		}
		assertExpectedBackend(response.backend);
		const document = parseDocument(response.result.document);
		if (document.schemaVersion > readerVersion) throw invalidResponse();
		return { backend: response.backend, document, readerVersion };
	};
	return {
		async get() {
			try {
				try {
					return await read(2);
				} catch (error) {
					// A backend that predates launch features answers version 1.
					if (!dureBackendCapabilityMissing(error, PROVIDER_LAUNCH_FEATURES_CAPABILITY)) {
						throw error;
					}
					return await read(1);
				}
			} catch (error) {
				throw asTypedFailure(error);
			}
		},
		async put(request) {
			if (
				!schemaVersion(request.schemaVersion) ||
				!TOKEN.test(request.idempotencyKey) ||
				!safeRevision(request.expectedRevision)
			) {
				throw new ProviderLaunchDefaultsError(
					"provider_launch_defaults_request_invalid",
					"Provider launch defaults write input is invalid.",
				);
			}
			try {
				const routeAuthority =
					backendAuthority.currentRouteAuthority() ??
					(await resolveSelectedDureBackendRouteAuthority(
						profileId,
						options?.invokeCommand,
					));
				assertExpectedBackend(routeAuthority.backend);
				const response = await backendRequest(
					"provider_launch_defaults.put",
					{
						schemaVersion: request.schemaVersion,
						idempotencyKey: request.idempotencyKey,
						expectedRevision: request.expectedRevision,
						defaults: request.defaults,
					},
					{ kind: "exact", authority: routeAuthority },
				);
				if (
					!onlyKeys(response.result, ["schemaVersion", "receipt"]) ||
					response.result.schemaVersion !== 1
				) {
					throw invalidResponse();
				}
				assertExpectedBackend(response.backend);
				return {
					backend: response.backend,
					receipt: parseReceipt(response.result.receipt, request),
				};
			} catch (error) {
				throw asTypedFailure(error);
			}
		},
	};
}

const synchronizationByProfile = new Map<string, Promise<void>>();

function legacyDefaults(
	legacy: Partial<Record<Provider, boolean>>,
): ProviderLaunchDefaultsDocumentV1["defaults"] {
	return Object.fromEntries(
		Object.entries(legacy).map(([providerId, bypass]) => [
			providerId,
			{
				permissionMode: bypass ? "bypass_approvals" : "require_approvals",
			},
		]),
	) as ProviderLaunchDefaultsDocumentV1["defaults"];
}

async function legacyMigrationIdempotencyKey(
	defaults: ProviderLaunchDefaultsDocumentV1["defaults"],
): Promise<string> {
	const canonical = JSON.stringify(
		Object.fromEntries(
			Object.entries(defaults).sort(([left], [right]) =>
				left.localeCompare(right),
			),
		),
	);
	return `frontend-provider-defaults-v1:${await sha256Hex(new TextEncoder().encode(canonical))}`;
}

export async function synchronizeProviderLaunchDefaults(
	profileId = "local",
): Promise<void> {
	const existing = synchronizationByProfile.get(profileId);
	if (existing) return existing;
	const synchronization = (async () => {
		const transport = createProviderLaunchDefaultsTransport({ profileId });
		const legacy = useStore.getState().legacySkipPermissions;
		const projection = await loadProviderLaunchDefaultsProjection(
			legacy,
			transport,
		);
		useStore.getState().applyProviderLaunchDefaultsProjection(projection, profileId);
	})();
	synchronizationByProfile.set(profileId, synchronization);
	try {
		await synchronization;
	} catch (error) {
		const failure = asTypedFailure(error);
		useStore.setState({ providerLaunchDefaultsError: failure.code });
		throw failure;
	} finally {
		synchronizationByProfile.delete(profileId);
	}
}

export async function ensureProviderLaunchDefaultsProjection(
	profileId = "local",
): Promise<void> {
	await synchronizeProviderLaunchDefaults(profileId);
}

export async function loadProviderLaunchDefaultsProjection(
	legacy: Partial<Record<Provider, boolean>> | undefined,
	transport: ProviderLaunchDefaultsTransport,
): Promise<ProviderLaunchDefaultsProjectionV1> {
	if (!legacy) return transport.get();
	const defaults = legacyDefaults(legacy);
	// Legacy settings knew only permissions; a version 1 write keeps features.
	const migrated = await transport.put({
		schemaVersion: 1,
		idempotencyKey: await legacyMigrationIdempotencyKey(defaults),
		expectedRevision: 0,
		defaults,
	});
	const projection = await transport.get();
	if (
		projection.backend.id !== migrated.backend.id ||
		projection.backend.generation !== migrated.backend.generation
	) {
		throw new ProviderLaunchDefaultsError(
			"provider_launch_defaults_backend_changed",
			"Dure backend changed while legacy provider defaults were being migrated.",
		);
	}
	return projection;
}

function updateIdempotencyKey(): string {
	const nonce =
		globalThis.crypto?.randomUUID?.().replace(/-/g, "") ??
		`${Date.now().toString(36)}${Math.random().toString(36).slice(2)}`;
	return `provider-defaults-ui:${nonce}`;
}

const writesByProfile = new Map<string, Promise<unknown>>();

/** Runs `write` after every write already queued for the backend `profileId`,
 * so two switches flipped together both land. */
function oneWriteAtATime<T>(
	profileId: string,
	write: () => Promise<T>,
): Promise<T> {
	const previous = writesByProfile.get(profileId) ?? Promise.resolve();
	const next = previous.catch(() => {}).then(write);
	const settled = next.catch(() => {});
	writesByProfile.set(profileId, settled);
	void settled.then(() => {
		if (writesByProfile.get(profileId) === settled) writesByProfile.delete(profileId);
	});
	return next;
}

/** A provider entry as a change leaves it. */
type ProviderLaunchDefaultChange = (
	entry: ProviderLaunchDefaultV1,
) => ProviderLaunchDefaultV1;

/** Turns one launch feature on or off and keeps the entry's other values. */
export function launchFeatureChange(
	feature: string,
	enabled: boolean,
): ProviderLaunchDefaultChange {
	return (entry) => {
		const features = (entry.features ?? []).filter((name) => name !== feature);
		if (enabled) features.push(feature);
		features.sort();
		return {
			permissionMode: entry.permissionMode,
			...(features.length > 0 ? { features } : {}),
		};
	};
}

/** Write the selected entries as `change` leaves it, over the document as
 * the backend behind `transport` has it now, and answer what it then holds.
 * Every launch default a person changes, on this computer's backend or on
 * another, goes through here, so a write keeps what it does not change.
 * `project` sees each document read or written. */
async function writeProviderLaunchDefaultEntry(
	transport: ProviderLaunchDefaultsTransport,
	provider: Provider | readonly Provider[],
	change: ProviderLaunchDefaultChange,
	project: (projection: ProviderLaunchDefaultsProjectionV1) => void,
): Promise<ProviderLaunchDefaultsProjectionV1> {
	const projection = await transport.get();
	project(projection);
	const current = projection.document;
	const defaults = { ...current.defaults };
	const providers = [provider].flat();
	for (const id of providers) {
		const entry = change(defaults[id] ?? { permissionMode: "require_approvals" });
		if (projection.readerVersion < 2 && entry.features?.length) {
			throw new ProviderLaunchDefaultsError(
				"provider_launch_features_unsupported",
				"This Dure backend predates launch features.",
			);
		}
		defaults[id] = entry;
	}
	const { backend, receipt } = await transport.put({
		schemaVersion: projection.readerVersion,
		idempotencyKey: updateIdempotencyKey(),
		expectedRevision: current.revision,
		defaults,
	});
	const written = {
		backend,
		document: receipt.document,
		readerVersion: projection.readerVersion,
	};
	project(written);
	if (providers.some(id => {
		const stored = receipt.document.defaults[id];
		return stored?.permissionMode !== defaults[id].permissionMode || !sameFeatures(stored, defaults[id]);
	})) {
		throw new ProviderLaunchDefaultsError(
			"provider_launch_defaults_revision_conflict",
			"Provider launch defaults changed before the update committed.",
		);
	}
	return written;
}

/** Change the selected entries on this computer's backend and project the
 * result into the store. */
function updateLocalProviderLaunchDefault(
	provider: Provider | readonly Provider[],
	change: ProviderLaunchDefaultChange,
): Promise<void> {
	const profileId = "local";
	return oneWriteAtATime(profileId, async () => {
		try {
			await synchronizeProviderLaunchDefaults(profileId);
			const state = useStore.getState();
			const expectedBackend = state.providerLaunchDefaultsBackend;
			if (!state.providerLaunchDefaults || !expectedBackend) {
				throw new ProviderLaunchDefaultsError(
					"provider_launch_defaults_unavailable",
					"Provider launch defaults have not been projected.",
				);
			}
			if (state.providerLaunchDefaultsProfileId !== profileId) {
				throw new ProviderLaunchDefaultsError(
					"provider_launch_defaults_backend_changed",
					"The selected Dure backend changed before provider defaults could be updated.",
				);
			}
			await writeProviderLaunchDefaultEntry(
				createProviderLaunchDefaultsTransport({ profileId, expectedBackend }),
				provider,
				change,
				(projection) =>
					useStore
						.getState()
						.applyProviderLaunchDefaultsProjection(projection, profileId),
			);
		} catch (error) {
			const failure = asTypedFailure(error);
			useStore.setState({ providerLaunchDefaultsError: failure.code });
			throw failure;
		}
	});
}

export function updateProviderLaunchPermissionDefault(
	provider: Provider | readonly Provider[],
	bypass: boolean,
): Promise<void> {
	const permissionMode: ProviderLaunchPermissionModeV1 = bypass
		? "bypass_approvals"
		: "require_approvals";
	return updateLocalProviderLaunchDefault(provider, (entry) => ({
		...entry,
		permissionMode,
	}));
}

/** Turn one of a provider's launch features on or off on this computer's
 * backend. Only a backend that answered in version 2 stores them. */
export function updateProviderLaunchFeature(
	provider: Provider,
	feature: string,
	enabled: boolean,
): Promise<void> {
	return updateLocalProviderLaunchDefault(
		provider,
		launchFeatureChange(feature, enabled),
	);
}

/** Change one provider's entry on another backend, the backend profile
 * `profileId` reaches, and answer what that backend then holds. Nothing of
 * this computer's own launch defaults goes with it, and the store's
 * projection stays this computer's. With `expectedBackend`, a backend that
 * changed since is refused. `project` sees each document read or written. */
export function updateBackendProviderLaunchDefault(
	profileId: string,
	provider: Provider,
	change: ProviderLaunchDefaultChange,
	{
		expectedBackend,
		project,
	}: {
		expectedBackend?: DureBackendIdentity;
		project: (projection: ProviderLaunchDefaultsProjectionV1) => void;
	},
): Promise<ProviderLaunchDefaultsProjectionV1> {
	if (profileId === "local") {
		return Promise.reject(
			new ProviderLaunchDefaultsError(
				"provider_launch_defaults_request_invalid",
				"This computer's launch defaults are written through its own projection.",
			),
		);
	}
	return oneWriteAtATime(profileId, () =>
		writeProviderLaunchDefaultEntry(
			createProviderLaunchDefaultsTransport({ profileId, expectedBackend }),
			provider,
			change,
			project,
		).catch((error) => {
			throw asTypedFailure(error);
		}),
	);
}

/** Read another backend's launch defaults, the backend profile `profileId`
 * reaches, without touching this computer's projection. */
export function readBackendProviderLaunchDefaults(
	profileId: string,
): Promise<ProviderLaunchDefaultsProjectionV1> {
	return createProviderLaunchDefaultsTransport({ profileId }).get();
}

export function installProviderLaunchDefaultsProjection(): () => void {
	let disposed = false;
	const refresh = () => {
		if (disposed || document.visibilityState === "hidden") return;
		void synchronizeProviderLaunchDefaults().catch((error) => {
			if (!disposed) console.warn("[provider launch defaults]", error);
		});
	};
	refresh();
	window.addEventListener("focus", refresh);
	document.addEventListener("visibilitychange", refresh);
	return () => {
		disposed = true;
		window.removeEventListener("focus", refresh);
		document.removeEventListener("visibilitychange", refresh);
	};
}
