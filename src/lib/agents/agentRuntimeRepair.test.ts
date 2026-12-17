import { describe, expect, it } from "vitest";
import {
	agentRuntimeRepair,
	sameAgentRuntimeRepair,
} from "@/lib/agents/agentRuntimeRepair";
import type { DureAgentRuntimeInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const routeAuthority = testDureBackendRouteAuthority("local", "backend-1");
const change = {
	agentId: "agent-1",
	operationId: "switch-1",
	journalRevision: 3,
	targetInteractionProfile: "structured_protocol",
	targetExecutionProfile: { kind: "provider_default" },
	backend: routeAuthority.backend,
	backendProfileId: routeAuthority.profileId,
	routeAuthority,
} as const;

describe("agent runtime repair", () => {
	it("reads the change an inspection shows parked for repair", () => {
		expect(
			agentRuntimeRepair({
				...change,
				state: "repair_required",
				failureKind: "credential_unavailable",
				providerCode: "codex_app_server_credential_unavailable",
			}),
		).toEqual({
			operationId: "switch-1",
			providerCode: "codex_app_server_credential_unavailable",
			routeAuthority,
		});
	});

	it("reads nothing parked from a change in progress or a settled runtime", () => {
		const inProgress: DureAgentRuntimeInspectResultV1 = {
			...change,
			state: "transitioning",
			stage: "source_stopped",
		};
		const unmanaged: DureAgentRuntimeInspectResultV1 = {
			state: "unmanaged",
			agentId: "agent-1",
			backend: routeAuthority.backend,
			backendProfileId: routeAuthority.profileId,
			routeAuthority,
		};
		expect(agentRuntimeRepair(inProgress)).toBeUndefined();
		expect(agentRuntimeRepair(unmanaged)).toBeUndefined();
	});

	it("tells one parked change from another", () => {
		const repair = {
			operationId: "switch-1",
			providerCode: "launch_failed",
			routeAuthority,
		};
		expect(sameAgentRuntimeRepair(repair, { ...repair })).toBe(true);
		expect(sameAgentRuntimeRepair(undefined, undefined)).toBe(true);
		expect(sameAgentRuntimeRepair(repair, undefined)).toBe(false);
		expect(
			sameAgentRuntimeRepair(repair, { ...repair, operationId: "repair-2" }),
		).toBe(false);
		expect(
			sameAgentRuntimeRepair(repair, {
				...repair,
				routeAuthority: testDureBackendRouteAuthority("local", "backend-2"),
			}),
		).toBe(false);
	});
});
