import {
	executeManagedAgentRehost,
	executeUnavailableManagedAgentRecovery,
	inspectDisconnectedManagedAgentRecovery,
	inspectManagedAgentRehost,
	type ManagedAgentRehostInspection,
} from "@/lib/sessions/managed/managedAgentRehost";

export function inspectManagedAgentRecoveryRequest(
	name: string,
	panelId: string | undefined,
	conversationId: string | undefined,
) {
	return conversationId
		? inspectDisconnectedManagedAgentRecovery(name, conversationId, panelId)
		: inspectManagedAgentRehost(name, panelId);
}

export function executeManagedAgentRecoveryRequest(
	inspection: ManagedAgentRehostInspection,
) {
	return inspection.sourceLifecycle === "ready"
		? executeManagedAgentRehost(inspection)
		: executeUnavailableManagedAgentRecovery(inspection);
}
