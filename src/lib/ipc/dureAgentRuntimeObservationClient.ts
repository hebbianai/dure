import type {
	DureAgentRuntimeInspectResultV1,
	DureAgentRuntimeProjectionInspectResultV1,
} from "@/lib/ipc/dureAgentRuntimeTypes";
import type {
	DureBackendOperation,
	DureBackendRequestRouteV1,
	DureBackendResponse,
	DureBackendRequester,
} from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import {
	type AgentRuntimeChange,
	type AgentRuntimeChangeOutcome,
	agentRuntimeChangeOutcome,
	agentRuntimeHibernateBody,
	agentRuntimeWakeBody,
	type AgreedProcessesV1,
	type BackgroundProcessesV1,
	parseAgreedProcesses,
	parseBackgroundProcesses,
	type RuntimeHibernateIntent,
} from "../../../cli/lib/contracts/agent-runtime.mjs";

export interface DureAgentRuntimeObservationClient {
	hibernate(
		request: RuntimeHibernateIntent & {
			routeAuthority: DureBackendRouteAuthorityV1;
		},
	): Promise<
		DureAgentRuntimeProjectionInspectResultV1 & {
			/** What became of the processes the request carried. */
			agreedProcesses?: AgreedProcessesV1;
		}
	>;
	/** The processes a restart that ends the agent's background work stops
	 * when it carries them back (#4681). None where the backend names none,
	 * as one from before does. */
	backgroundProcesses(agentId: string): Promise<BackgroundProcessesV1>;
	wake(
		request: Extract<DureAgentRuntimeInspectResultV1, { state: "dormant" }>,
		expectedProviderConversationRef?: string,
	): Promise<DureAgentRuntimeProjectionInspectResultV1>;
	inspect(agentId: string): Promise<DureAgentRuntimeProjectionInspectResultV1>;
	inspectExact(
		agentId: string,
		routeAuthority: DureBackendRouteAuthorityV1,
	): Promise<DureAgentRuntimeProjectionInspectResultV1>;
	/** One exact read that says what became of `change`, by the contract's
	 * reader of the backend's answer as it was sent (#2662). */
	inspectChange(
		agentId: string,
		routeAuthority: DureBackendRouteAuthorityV1,
		change: AgentRuntimeChange,
	): Promise<{
		outcome: AgentRuntimeChangeOutcome;
		observed: DureAgentRuntimeProjectionInspectResultV1;
	}>;
}

/** Observation and deferred lifecycle share the same carrier/parser. Reading
 * a dormant runtime never grants wake authority or launches a provider. */
export function createRuntimeObservationClient({
	profileId,
	request,
	parse,
	invalid,
	normalizeError,
}: {
	profileId: string;
	request: DureBackendRequester;
	parse(
		response: DureBackendResponse,
		agentId: string,
	): DureAgentRuntimeProjectionInspectResultV1;
	invalid(): Error;
	normalizeError(error: unknown): unknown;
}): DureAgentRuntimeObservationClient {
	async function send(
		operation: DureBackendOperation,
		body: Record<string, unknown> & { schemaVersion: 1; agentId: string },
		route: DureBackendRequestRouteV1,
	) {
		if (route.kind === "exact" && route.authority.profileId !== profileId)
			throw invalid();
		return request(operation, body, route);
	}
	async function read(agentId: string, route: DureBackendRequestRouteV1) {
		if (!isDureDomainIdV1(agentId)) throw invalid();
		return send(
			"agent_runtime.projection.inspect",
			{ schemaVersion: 1, agentId },
			route,
		);
	}
	async function inspect(agentId: string, route: DureBackendRequestRouteV1) {
		return parse(await read(agentId, route), agentId);
	}
	function mutate(...args: Parameters<typeof send>) {
		return send(...args)
			.then((response) => parse(response, args[1].agentId))
			.catch((error: unknown) => {
				throw normalizeError(error);
			});
	}
	return {
		inspect: (agentId) =>
			inspect(agentId, { kind: "complete_selected_snapshot" }),
		inspectExact: (agentId, authority) =>
			inspect(agentId, { kind: "exact", authority }),
		inspectChange: async (agentId, authority, change) => {
			const response = await read(agentId, { kind: "exact", authority });
			const observed = parse(response, agentId);
			return {
				outcome: agentRuntimeChangeOutcome(response.result, change),
				observed,
			};
		},
		hibernate: async ({
			agentId,
			expectedSourceRevision,
			wakeAfterStop,
			scheduledWorkHolds,
			stopBackgroundWork,
			stopProcesses,
			endedConversation,
			routeAuthority,
		}) => {
			const body = agentRuntimeHibernateBody({
				agentId,
				expectedSourceRevision,
				wakeAfterStop,
				scheduledWorkHolds,
				stopBackgroundWork,
				stopProcesses,
				endedConversation,
			});
			if (!body) throw invalid();
			try {
				const response = await send(
					"agent_runtime.hibernate",
					{ ...body },
					{ kind: "exact", authority: routeAuthority },
				);
				const agreedProcesses = parseAgreedProcesses(
					response.result.agreedProcesses,
				);
				return {
					...parse(response, agentId),
					...(agreedProcesses ? { agreedProcesses } : {}),
				};
			} catch (error) {
				throw normalizeError(error);
			}
		},
		backgroundProcesses: async (agentId) => {
			if (!isDureDomainIdV1(agentId)) throw invalid();
			const { result } = await send(
				"agent_runtime.at_rest.inspect",
				{ schemaVersion: 1, agentId },
				{ kind: "complete_selected_snapshot" },
			);
			return (
				parseBackgroundProcesses(result) ?? {
					backgroundProcesses: [],
					moreBackgroundProcesses: 0,
				}
			);
		},
		wake: async (source, expectedProviderConversationRef) => {
			if (source.state !== "dormant" || source.stage !== "source_stopped")
				throw invalid();
			const body = agentRuntimeWakeBody({
				agentId: source.agentId,
				operationId: source.operationId,
				expectedJournalRevision: source.journalRevision,
				expectedProviderConversationRef,
			});
			if (!body) throw invalid();
			return mutate(
				"agent_runtime.wake",
				{ ...body },
				{ kind: "exact", authority: source.routeAuthority },
			);
		},
	};
}
