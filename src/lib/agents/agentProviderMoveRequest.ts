import { create } from "zustand";
import { isMoveAsking, isMoveAtLimit, isSwitchNotFailed } from "@/lib/agents/accountSwitchFailure";
import { agentCredentialPort } from "@/lib/agents/agentCredentialPort";
import { providerMoveFailureReason } from "@/lib/agents/providerMove";
import { usageLimitHandoffState } from "@/lib/agents/usageLimitHandoffState";
import { t } from "@/lib/i18n";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { dismissToast, showErrorToast, showToast } from "@/lib/toast";
import { PROVIDERS, type Provider } from "@/types";

/** A move to another provider chosen in a menu (#2857). */
interface ProviderMoveRequest {
	readonly agentId: string;
	readonly backendProfileId: string | undefined;
	readonly provider: Provider;
	readonly credentialId: string;
}

/** The move that would stop work, until its person answers. The question is
 * the window's: the menu that chose the move has closed. */
export const useAgentProviderMoveQuestion = create<{
	question: { readonly move: ProviderMoveRequest; readonly revision: number } | null;
}>(() => ({ question: null }));

export const closeAgentProviderMoveQuestion = () => useAgentProviderMoveQuestion.setState({ question: null });

/** Moves an agent to another provider's login. Work that runs is stopped only
 * at `stopAtRevision`, the state its person agreed to stop; without it the
 * window asks first. */
export async function moveAgentToProvider(move: ProviderMoveRequest, stopAtRevision?: number): Promise<void> {
	const { agentId, backendProfileId, provider, credentialId } = move;
	const target = PROVIDERS[provider].label;
	const moving = showToast(t("agents.chat.recovery.goOnWithMoving", { provider: target }), { ms: 60_000 });
	try {
		await usageLimitHandoffState.settleBy(
			usageLimitHandoffState.beginAgain(agentId, { provider, credentialId }),
			() =>
				agentCredentialPort(agentId, backendProfileId).switch(credentialId, {
					targetProviderId: provider,
					...(stopAtRevision !== undefined && { stopAtRevision }),
				}),
			stopAtRevision !== undefined,
		);
	} catch (error) {
		if (error instanceof DureAgentRuntimeSourceActiveError && error.waitable && error.expectedSourceRevision !== undefined) {
			useAgentProviderMoveQuestion.setState({ question: { move, revision: error.expectedSourceRevision } });
			return;
		}
		const reason = providerMoveFailureReason(error instanceof Error ? error.message : String(error));
		// One that waits for the folder's answer, goes on or may have gone
		// through didn't fail: its own sentence says so (#2662).
		if (isMoveAsking(error) || isMoveAtLimit(error) || isSwitchNotFailed(error)) showToast(reason, { ms: 10_000 });
		else showErrorToast(t("agents.chat.recovery.goOnWithFailed", { provider: target, reason }));
	} finally {
		dismissToast(moving);
	}
}
