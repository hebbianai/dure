import {
	validChoice,
	workLevels,
	type WorkChoice,
	type WorkLevel,
} from "../../../cli/lib/contracts/work-levels.mjs";
import type { RecoverySettingsSnapshot } from "@/lib/ipc/dureAccountRecovery";
import { asRecord } from "@/lib/payloadGuards";
import {
	sameDureBackendRouteAuthority,
	type DureBackendRouteAuthorityV1,
} from "@/lib/ipc/dureBackendRoute";

type Suggestions = Record<WorkLevel, WorkChoice[]>;

/** Catalog metadata describes supported efforts. It never proves sign-in. */
export type WorkLevelCatalog =
	| { state: "ready"; levels: Suggestions }
	| { state: "unavailable"; reason: "not_allowed" | "signed_out" | "unconfirmed" };

export function parseWorkLevelCatalog(value: unknown): WorkLevelCatalog | undefined {
	const field = asRecord(value);
	if (!field) return;
	if (field.state === "unavailable") {
		const { reason } = field;
		if (reason === "not_allowed" || reason === "signed_out" || reason === "unconfirmed") {
			return { state: field.state, reason };
		}
		return;
	}
	const lists = asRecord(field.levels);
	if (field.state !== "ready" || !lists) return;
	const levels: Suggestions = { hard: [], medium: [], easy: [] };
	for (const level of workLevels) {
		const entries = lists[level];
		if (!Array.isArray(entries)) return;
		for (const entry of entries) {
			if (!validChoice(entry) || !["fixed", "auto"].includes(entry.effort.kind)) return;
			levels[level].push(entry);
		}
	}
	return { state: field.state, levels };
}

/** Pass the immutable observation used for the catalog request. A new
 * observation, even of the same default profile, invalidates that answer. */
export interface CatalogLogin {
	readonly routeAuthority: DureBackendRouteAuthorityV1;
	readonly providerId: string;
	readonly referenceId: string | null;
	readonly credentialGeneration: string | null;
	readonly recovery?: Pick<RecoverySettingsSnapshot, "providerId" | "profiles" | "logins" | "routeAuthority">;
	readonly directory?: string;
	readonly localIdentity?: {
		readonly providerId: string;
		readonly directory?: string;
		readonly status: string;
	};
	readonly current: boolean;
}

/** Only the current provider_recovery.get and accountLoginIdentity observations
 * belong here. A stale display identity retained after a failed read is not evidence. */
function confirmedLogin(login: CatalogLogin): boolean | null {
	const { recovery, providerId, referenceId, credentialGeneration, routeAuthority, localIdentity } = login;
	if (referenceId !== null) {
		if (!credentialGeneration || !recovery || recovery.providerId !== providerId ||
			!sameDureBackendRouteAuthority(routeAuthority, recovery.routeAuthority)) return null;
		const matching = recovery.profiles.filter((p) => p.providerId === providerId &&
			(p.referenceId === referenceId || p.credentialGeneration === credentialGeneration));
		if (matching.length !== 1 || matching[0].referenceId !== referenceId ||
			matching[0].credentialGeneration !== credentialGeneration) return null;
		const reading = recovery.logins?.get(credentialGeneration);
		if (reading?.signedOut || reading?.signedIn === false) return false;
		if (reading?.signedIn === true) return true;
	} else if (credentialGeneration !== null || login.directory !== undefined) return null;
	if (routeAuthority.target.source !== "local" || localIdentity?.providerId !== providerId ||
		localIdentity.directory !== login.directory || (referenceId !== null && !login.directory)) return null;
	if (localIdentity.status === "authenticated") return true;
	return localIdentity.status === "unauthenticated" ? false : null;
}

export interface WorkCatalogRead {
	readonly login: CatalogLogin;
	readonly result:
		| { state: "pending" | "failed" }
		| { state: "answered"; observed: CatalogLogin; workLevels?: WorkLevelCatalog };
}

export function workLevelSuggestions(
	target: DureBackendRouteAuthorityV1,
	reads: readonly WorkCatalogRead[],
	expectedProviderIds: readonly string[],
) {
	// The provider list belongs to the target, independently of which
	// account lists have loaded. A missing read is still outstanding.
	const expected = new Set(expectedProviderIds);
	const missing = new Set(expected);
	const suggestions: Suggestions = { hard: [], medium: [], easy: [] };
	const pending = new Set<string>();
	const failed = new Set<string>();
	const unconfirmed = new Set<string>();
	for (const { login, result } of reads) {
		const id = login.providerId;
		if (!expected.has(id)) continue;
		missing.delete(id);
		if (result.state === "pending") {
			pending.add(id);
			continue;
		}
		if (!sameDureBackendRouteAuthority(target, login.routeAuthority) || !login.current ||
			(login.referenceId !== null && !login.credentialGeneration) ||
			(result.state === "answered" && result.observed !== login)) {
			unconfirmed.add(id);
			continue;
		}
		const signedIn = confirmedLogin(login);
		if (signedIn === false) continue;
		if (result.state !== "answered") {
			failed.add(id);
			continue;
		}
		const data = result.workLevels;
		if (data?.state === "unavailable" && data.reason !== "unconfirmed") continue;
		if (signedIn !== true || data?.state === "unavailable") {
			unconfirmed.add(id);
			continue;
		}
		if (!data || workLevels.some((level) => data.levels[level].some((c) => c.providerId !== id))) {
			failed.add(id);
			continue;
		}
		for (const level of workLevels) {
			for (const choice of data.levels[level]) {
				if (!suggestions[level].some((c) => c.providerId === id && c.model === choice.model)) {
					suggestions[level].push(choice);
				}
			}
		}
	}
	for (const id of missing) pending.add(id);
	return {
		suggestions,
		complete: !pending.size && !failed.size && !unconfirmed.size,
		pending: [...pending],
		failed: [...failed],
		unconfirmed: [...unconfirmed],
	};
}
