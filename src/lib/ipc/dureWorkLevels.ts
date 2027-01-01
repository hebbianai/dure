import {
	validWorkLevels,
	type WorkLevelEditV1,
	type WorkLevelsV1,
} from "../../../cli/lib/contracts/work-levels.mjs";
import { type WorkCatalogRead, workLevelSuggestions } from "@/lib/agents/workLevelSuggestions";
import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	DureBackendRequestError,
	type DureBackendInvoke,
} from "./dureBackend";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";

export function workLevelStorageAvailable(profile: {
	protocolSupported?: unknown;
	storesWorkLevels?: unknown;
}) {
	return profile.protocolSupported === true && profile.storesWorkLevels === true;
}

export interface WorkLevelsSnapshot extends WorkLevelsV1 {
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

/** One instance per picker. Reading a new route or closing the picker
 * invalidates every reply still in flight, including one from a previous
 * visit to the same computer. Only a displayed snapshot can be edited. */
export function createWorkLevelsClient(invokeCommand?: DureBackendInvoke) {
	const request = createDureBackendRequester({
		invokeCommand,
		invalidResponseCode: "backend_transport_malformed_response",
		invalidResponseMessage: t("ipc.agentRuntime.invalidResponse"),
		backendChangedCode: "backend_transport_authority_changed",
		backendChangedMessage: t("ipc.dureBackend.generationChanged"),
		requestFailedCode: "backend_operation_failed",
		requestFailedMessage: t("ipc.agentRuntime.requestFailed"),
	});
	let epoch = 0;
	let current: WorkLevelsSnapshot | undefined;
	let latest: ReturnType<typeof workLevelSuggestions> | undefined;
	function close() {
		latest = undefined;
		epoch++;
		current = undefined;
	}
	async function call(authority: DureBackendRouteAuthorityV1, edit?: WorkLevelEditV1) {
		const version = epoch;
		try {
			const { result, routeAuthority } = await request(
				edit ? "work_levels.put" : "work_levels.get",
				edit ? { ...edit } : { schemaVersion: 1 },
				{ kind: "exact", authority },
			);
			if (version !== epoch) return;
			const { document, conflict } = result;
			if (result.schemaVersion !== 1 || !validWorkLevels(document) || typeof conflict !== "boolean" ||
				(conflict && (!edit || document.revision === edit.expectedRevision)) ||
				(edit && !conflict && document.revision !== edit.expectedRevision &&
					document.revision !== edit.expectedRevision + 1)) {
				throw new DureBackendRequestError("backend_transport_malformed_response",
					t("ipc.agentRuntime.invalidResponse"), { kind: "contract" });
			}
			current = { ...document, routeAuthority };
			return { snapshot: current, conflict };
		} catch (error) {
			if (version === epoch) throw error;
		}
	}
	return {
		close,
		async read(
			profile: { id: string; protocolSupported: boolean; storesWorkLevels?: true },
			authority: DureBackendRouteAuthorityV1,
		) {
			close();
			if (profile.id !== authority.profileId || !workLevelStorageAvailable(profile)) {
				throw new DureBackendRequestError("backend_capability_required",
					t("ipc.dureBackend.operationNotListed"), { kind: "contract" });
			}
			return (await call(authority))?.snapshot;
		},
		suggestions(
			snapshot: WorkLevelsSnapshot,
			reads: readonly WorkCatalogRead[],
			expectedProviderIds: readonly string[],
		) {
			if (snapshot !== current) return;
			latest = expectedProviderIds.length
				? workLevelSuggestions(snapshot.routeAuthority, reads, expectedProviderIds)
				: undefined;
			return latest;
		},
		async edit(
			snapshot: WorkLevelsSnapshot,
			level: WorkLevelEditV1["level"],
			change: WorkLevelEditV1["change"],
			editWithout?: ReturnType<typeof workLevelSuggestions>,
		) {
			if (snapshot !== current) return;
			// The first edit freezes a whole list. Once reads settle, a
			// partial list needs consent to this exact set of omissions.
			if (change.kind === "set" && snapshot.levels[level] === undefined &&
				(!latest || latest.pending.length || (!latest.complete && editWithout !== latest))) return;
			epoch++;
			current = undefined;
			return call(snapshot.routeAuthority, {
				schemaVersion: 1, expectedRevision: snapshot.revision, level, change,
			});
		},
	};
}
