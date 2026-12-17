import type { DureAgentRuntimeInspectResultV1 } from "@/lib/ipc/dureAgentRuntime";
import {
	type DureBackendRouteAuthorityV1,
	sameDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackendRoute";

/** A runtime change, such as an account switch, whose provider did not
 * start. The backend stopped the Agent's runtime for that change and parked
 * it for repair: nothing runs, and input queued for the Agent waits. Resume
 * restarts the Agent as it was before the change, as `dure runs resume`
 * does. */
export interface AgentRuntimeRepair {
	/** The parked change; Resume repairs only this one. */
	readonly operationId: string;
	/** Why its provider did not start, in the provider's diagnostic code. */
	readonly providerCode: string;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

/** The change a runtime inspection shows parked for repair, if any. */
export function agentRuntimeRepair(
	observation: DureAgentRuntimeInspectResultV1,
): AgentRuntimeRepair | undefined {
	if (observation.state !== "repair_required") return undefined;
	return {
		operationId: observation.operationId,
		providerCode: observation.providerCode,
		routeAuthority: observation.routeAuthority,
	};
}

export function sameAgentRuntimeRepair(
	left: AgentRuntimeRepair | undefined,
	right: AgentRuntimeRepair | undefined,
): boolean {
	if (!left || !right) return left === right;
	return (
		left.operationId === right.operationId &&
		left.providerCode === right.providerCode &&
		sameDureBackendRouteAuthority(left.routeAuthority, right.routeAuthority)
	);
}
