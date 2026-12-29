import { credentialSwitchFailureDescription } from "@/lib/agents/credentialSwitchFailureDescription";
import { ACTIVE_PROVIDER_IDS, PROVIDERS } from "@/lib/agents/providerCatalog";
import { t } from "@/lib/i18n";
import type { DureProviderPermissionModeV1 } from "@/lib/ipc/dureAgentRuntimeTypes";
import { backendProfileDeclares, listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import { reportsQuotaGroups } from "@/lib/usage/quotaGroup";
import type { Provider } from "@/types";

/** The provider an agent on `provider` can go on with, as the same agent
 * (#2857), in the view it has: another provider that takes a moved agent there.
 * None for an agent in Plan, a mode no such provider has: only its person may
 * pick a wider one. */
export function providerMoveTarget(
	provider: Provider,
	permissionMode: DureProviderPermissionModeV1,
	terminal: boolean,
): Provider | undefined {
	if (!PROVIDERS[provider].structuredChat || permissionMode === "plan")
		return undefined;
	// Terminals move only between the providers that also take one.
	if (terminal && !PROVIDERS[provider].takesMovedTerminal) return undefined;
	const takes = terminal ? "takesMovedTerminal" : "takesMovedChat";
	return ACTIVE_PROVIDER_IDS.find((id) => id !== provider && PROVIDERS[id][takes] === true);
}

/** Whether an agent on `provider` that waits for its limit's reset may have a
 * way on before it: another model, or another provider. */
export function goesOnElsewhere(provider: Provider, terminal: boolean): boolean {
	return reportsQuotaGroups(provider) || providerMoveTarget(provider, "default", terminal) !== undefined;
}

/** Why the person's press didn't move the agent, for the line that says so. */
export function providerMoveFailureReason(error: string): string {
	return credentialSwitchFailureDescription(error) || t("agents.account.switchFailed");
}

const TERMINAL_MOVE_CAPABILITY = "agent_runtime.transition.provider_move.terminal.v1";
/** A backend that lacks it moves terminals to Codex alone. */
const TERMINAL_MOVE_TO_CLAUDE_CAPABILITY = "agent_runtime.transition.provider_move.terminal.to_claude.v1";

/** Whether `profileId`'s backend moves an agent in a terminal to `target`'s
 * terminal; not when that can't be read. */
export async function backendMovesTerminals(profileId: string, target: Provider): Promise<boolean> {
	const capability = target === "claude" ? TERMINAL_MOVE_TO_CLAUDE_CAPABILITY : TERMINAL_MOVE_CAPABILITY;
	try {
		return backendProfileDeclares(profileId, await listDureBackendProfilesIfAny(), capability);
	} catch {
		return false;
	}
}
