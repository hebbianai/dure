import type { AgentUpdateCandidate } from "@/lib/agents/agentUpdate";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";

/** What a backend lists when an agent's restart can wait for its scheduled
 * tasks (#2694). The automatic run asks for that on every restart, and the
 * app sends the field only to a backend that lists it. */
export const SCHEDULED_WORK_HOLDS_CAPABILITY =
	"agent_runtime.hibernate.wake_after_stop.scheduled_holds.v1";

/** Whether `profile`'s backend can restart agents so that their scheduled
 * tasks hold them. */
function holdsScheduledWork(profile: DureBackendProfileSummary): boolean {
	return (
		profile.protocolSupported &&
		!profile.missingCapabilities.includes(SCHEDULED_WORK_HOLDS_CAPABILITY)
	);
}

/** Whether the backend on this computer can restart agents so that their
 * scheduled tasks hold them, which "Update agents after each update" needs;
 * null when `profiles` has none for this computer. */
export function automaticAgentUpdateSupported(
	profiles: readonly DureBackendProfileSummary[],
): boolean | null {
	const local = profiles.filter((profile) => profile.kind === "local");
	if (local.length === 0) return null;
	return local.some(holdsScheduledWork);
}

/** Of `candidates`, the ones the automatic run takes: their backend, on this
 * computer or a server, can restart them so that their scheduled tasks hold
 * them. */
export function automaticAgentUpdateCandidates(
	candidates: readonly AgentUpdateCandidate[],
	profiles: readonly DureBackendProfileSummary[],
): AgentUpdateCandidate[] {
	return candidates.filter((candidate) => {
		const profile = profiles.find((one) => one.id === candidate.profileId);
		return profile !== undefined && holdsScheduledWork(profile);
	});
}
