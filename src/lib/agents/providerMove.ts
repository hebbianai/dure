import { credentialSwitchFailureDescription } from "@/lib/agents/credentialSwitchFailureDescription";
import { ACTIVE_PROVIDER_IDS, PROVIDERS } from "@/lib/agents/providerCatalog";
import { FOLDER_WAITING } from "@/lib/agents/startStepWords";
import { t } from "@/lib/i18n";
import type { DureProviderPermissionModeV1 } from "@/lib/ipc/dureAgentRuntimeTypes";
import { backendProfileDeclares, listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import { reportsQuotaGroups } from "@/lib/usage/quotaGroup";
import type { Agent, Provider } from "@/types";
import { AGENT_RUNTIME_MOVE_WHEN_IDLE_CAPABILITY } from "../../../cli/lib/contracts/agent-runtime.mjs";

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
	const others = ACTIVE_PROVIDER_IDS.filter((id) => id !== provider && PROVIDERS[id][takes] === true);
	// Codex took moved agents first, so older backends know the way there.
	return others.includes("codex") ? "codex" : others[0];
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

/** Why a move that waited for the turn's end was not made, from the code its
 * backend kept: one without words of its own says how to try again. */
export function waitingMoveEnded(provider: Provider, cause: string): string {
	const to = PROVIDERS[provider].label;
	if (cause === "agent_runtime_wake_at_limit") return t("agents.move.atLimit", { to });
	if (cause === FOLDER_WAITING) return t("agents.move.folderUntrusted", { to });
	if (cause === "deadline_passed") return t("agents.move.waitRanOut");
	const words = credentialSwitchFailureDescription(cause);
	return words && words !== cause ? words : t("agents.move.tryAgain", { to });
}

const TERMINAL_MOVE_CAPABILITY = "agent_runtime.transition.provider_move.terminal.v1";
/** Backends that lack these move agents to Codex alone. */
const MOVE_TO_CLAUDE_CAPABILITY = "agent_runtime.transition.provider_move.to_claude.v1";
const TERMINAL_MOVE_TO_CLAUDE_CAPABILITY = "agent_runtime.transition.provider_move.terminal.to_claude.v1";

/** What a backend declares when it moves an agent to `target` in the view it
 * has. None for a Chat to Codex, the first such move: a backend without it
 * refuses the press and says why. */
function moveCapability(target: Provider, terminal: boolean): string | undefined {
	if (terminal) return target === "claude" ? TERMINAL_MOVE_TO_CLAUDE_CAPABILITY : TERMINAL_MOVE_CAPABILITY;
	return target === "claude" ? MOVE_TO_CLAUDE_CAPABILITY : undefined;
}

/** A Chat's move that answers no stop starts no turn: the next message goes to
 * the new provider with what was said before. An older backend starts one. */
const MOVE_AT_REST_CAPABILITY = "agent_runtime.transition.provider_move.at_rest.v1";
/** A terminal's is told what was said before as its first message, answers in
 * one sentence and waits. An older backend lets it go on with the last turn. */
const TERMINAL_MOVE_AT_REST_CAPABILITY = "agent_runtime.transition.provider_move.terminal.at_rest.v1";

function moveCapabilities(target: Provider, terminal: boolean, atRest: boolean): readonly string[] {
	const capability = moveCapability(target, terminal);
	return [...(capability ? [capability] : []), ...(atRest ? [terminal ? TERMINAL_MOVE_AT_REST_CAPABILITY : MOVE_AT_REST_CAPABILITY] : [])];
}

/** Whether a move of an agent to `target` is offered only once
 * `backendMovesAgent` said that its backend makes it. */
export function asksBackendForMove(target: Provider, terminal: boolean, atRest = false): boolean {
	return moveCapabilities(target, terminal, atRest).length > 0;
}

/** Whether `profileId`'s backend moves an agent to `target` in the view it
 * has, `atRest` without starting work there; undefined when that can't be read. */
export async function backendMovesAgent(
	profileId: string,
	target: Provider,
	terminal: boolean,
	atRest = false,
): Promise<boolean | undefined> {
	return backendDeclares(profileId, moveCapabilities(target, terminal, atRest));
}

/** The provider a phone may let `agent` go on with: only where the agent's
 * backend, among the `profiles` this window knows, moves it at rest in the view
 * it has and keeps a move until its turn ends, since a phone never stops work. */
export function phoneProviderMoveTarget(
	agent: Pick<Agent, "provider" | "interactionProfile" | "runtimeBinding">,
	profileId: string | undefined,
	profiles: Parameters<typeof backendProfileDeclares>[1],
): Provider | undefined {
	const terminal = agent.runtimeBinding?.runtime === "hmux_managed_v1";
	if (!terminal && agent.interactionProfile?.kind !== "structured_protocol") return undefined;
	const target = providerMoveTarget(agent.provider, "default", terminal);
	if (!target || profileId === undefined) return undefined;
	return [...moveCapabilities(target, terminal, true), AGENT_RUNTIME_MOVE_WHEN_IDLE_CAPABILITY].every((capability) =>
		backendProfileDeclares(profileId, profiles, capability),
	)
		? target
		: undefined;
}

/** Whether `profileId`'s backend declares all of `capabilities`; undefined
 * when that can't be read. */
export async function backendDeclares(profileId: string, capabilities: readonly string[]): Promise<boolean | undefined> {
	if (capabilities.length === 0) return true;
	try {
		const profiles = await listDureBackendProfilesIfAny();
		if (!profiles.some(({ id }) => id === profileId)) return undefined;
		return capabilities.every((capability) => backendProfileDeclares(profileId, profiles, capability));
	} catch {
		return undefined;
	}
}
