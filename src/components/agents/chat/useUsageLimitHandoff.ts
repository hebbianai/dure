import { useCallback, useRef } from "react";
import { answerFailureOnce, type ProviderMoveTo, useProviderMovePress } from "@/components/agents/chat/useProviderMove";
import {
	type ProviderMoveOffer,
	recoveryAnswers,
	useUsageLimitDecision,
} from "@/components/agents/chat/useUsageLimitDecision";
import type {
	RecoveryHold,
	RecoveryObservation,
} from "@/lib/agents/accountRecoveryContract";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import type { AgentCredentialTransitionResult } from "@/lib/agents/agentCredentialTransition";
import type { LatestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import type { UsageLimitHandoffDecision } from "@/lib/agents/usageLimitHandoffPolicy";
import { t } from "@/lib/i18n";
import type { Provider } from "@/types";

/** Why recovery kept the conversation on its account, as the handoff's error
 * says it. */
const HELD_HANDOFF_TEXT: Readonly<Record<RecoveryHold, string>> = {
	pinned: "agents.recovery.heldPinned",
	unlisted: "agents.recovery.heldUnlisted",
	outside_group: "agents.recovery.heldOutsideGroup",
	other_organization: "agents.recovery.heldOtherOrganization",
	project_accounts: "agents.recovery.heldProjectAccounts",
};

export type UsageLimitHandoffView =
	| { readonly kind: "none" }
	/** This episode was already acted on (here or in a previous mount of the
	 * pane). `answered`: the failed turn goes on, so no action is left. */
	| { readonly kind: "handled"; readonly answered: boolean }
	| {
			readonly kind: "failed";
			readonly error: string;
			readonly decision?: UsageLimitHandoffDecision;
	  }
	| { readonly kind: "deciding" }
	| { readonly kind: "decided"; readonly decision: UsageLimitHandoffDecision }
	/** The backend continues the failed turn on the same account at `atMs`,
	 * after the limit resets; the person can still act first. */
	| {
			readonly kind: "continues";
			readonly atMs: number;
			readonly decision?: UsageLimitHandoffDecision;
	  };

/** Manual account suggestions and the backend's observed automatic outcome.
 * Mounting a conversation never changes its account or sends retained input. */
export function useUsageLimitHandoff({
	agentId,
	backendProfileId,
	provider,
	recovery: observed,
	accountMovesLocked,
	currentCredentialId,
	model,
	pool,
	failure,
	performAccountSwitch,
	held,
	heldDetailText,
	moveTo,
}: {
	readonly agentId: string;
	readonly backendProfileId?: string;
	readonly provider: Provider;
	readonly recovery?: RecoveryObservation | null;
	/** Why the backend's recovery keeps the conversation on its own account,
	 * and that account's name; a stop then says so instead of "no account". */
	readonly held?: {
		readonly reason: RecoveryHold;
		readonly account: string;
		readonly detail?: string;
		readonly project?: string;
	};
	/** Group boundary detail when recovery stopped without a `held` reason
	 * (for example, every mate in its group is signed out or full). */
	readonly heldDetailText?: string;
	/** The toolbar switcher's own disabled predicate; while true the pane
	 * neither offers nor performs an account move. */
	readonly accountMovesLocked: boolean;
	readonly currentCredentialId: string | undefined;
	/** The model the agent runs, none while it isn't known. */
	readonly model?: string | null;
	readonly pool: readonly AccountChoice[];
	readonly failure: LatestTurnFailure | undefined;
	readonly performAccountSwitch: (
		credentialId: string,
	) => Promise<AgentCredentialTransitionResult>;
	/** The provider this agent can go on with and its logins, and the move
	 * there; none where it can't. */
	readonly moveTo?: ProviderMoveTo;
}): {
	readonly view: UsageLimitHandoffView;
	readonly requestHandoff: () => Promise<void>;
	/** Another provider's login to go on with, once no account of this one
	 * has room, `moving` while the press is out; none in any other case. */
	readonly providerMove: ProviderMoveOffer | undefined;
	/** Why the person's press on the latest failure didn't move the agent,
	 * and where to; the offer itself comes back when it still holds. */
	readonly providerMoveFailure:
		| {
				readonly provider: Provider;
				readonly error: string;
				readonly failed: boolean;
		  }
		| undefined;
	readonly requestProviderMove: () => Promise<void>;
} {
	// A turn that a fault cut off waits for no account (#4529). An attempt that
	// answers an earlier limit does, whatever its own turn failed on.
	const recovery =
		failure?.reason === "provider_error" && observed?.failureItemId === failure.itemId
			? undefined
			: observed;
	const switchRef = useRef(performAccountSwitch);
	switchRef.current = performAccountSwitch;
	const failureRef = useRef(failure);
	failureRef.current = failure;
	const { credentialFailure, episode, decision, move, clear } =
		useUsageLimitDecision({
			agentId,
			backendProfileId,
			provider,
			currentCredentialId,
			model,
			pool,
			failure,
			moveTo,
		});
	const handled = episode !== undefined && episode.result.kind !== "failed";

	const requestHandoff = useCallback(async () => {
		if (accountMovesLocked || !decision) throw new Error("handoff_undecided");
		if (decision.kind === "refused") {
			throw new Error(
				`handoff_refused:${decision.code}: ${decision.nextAction}`,
			);
		}
		await answerFailureOnce(agentId, failureRef.current, () => switchRef.current(decision.targetCredentialId), {
			provider,
			credentialId: decision.targetCredentialId,
		});
		clear();
	}, [agentId, clear, decision, accountMovesLocked, provider]);

	const {
		moving,
		offer,
		failed: providerMoveFailure,
		request: requestProviderMove,
	} = useProviderMovePress({
		agentId,
		failure: credentialFailure,
		move,
		moveTo,
		locked: accountMovesLocked,
		handled,
		clear,
	});

	const view: UsageLimitHandoffView = !credentialFailure
		? { kind: "none" }
		: episode?.result.kind === "failed"
			? { kind: "failed", error: episode.result.error, decision }
			: handled
				? {
						kind: "handled",
						answered:
							episode.result.kind === "completed" && episode.result.continues,
					}
				: decision
					? { kind: "decided", decision }
					: { kind: "deciding" };
	if (!episode && recoveryAnswers(recovery)) {
		return {
			view: { kind: "handled", answered: true },
			requestHandoff,
			providerMove: undefined,
			providerMoveFailure: undefined,
			requestProviderMove,
		};
	}
	if (recovery && !episode && recovery.stopped?.kind !== "superseded") {
		if (
			recovery.resumeAtMs !== undefined &&
			!recovery.stopped &&
			recovery.turnState === null
		) {
			return {
				view: { kind: "continues", atMs: recovery.resumeAtMs, decision },
				requestHandoff,
				// The person may go on now rather than wait for the reset.
				providerMove: offer,
				providerMoveFailure,
				requestProviderMove,
			};
		}
		if (recovery.stopped || recovery.turnState === "failed") {
			const groupDetail = held?.detail ?? heldDetailText;
			const stopped =
				recovery.stopped?.kind === "exhausted" ||
				recovery.stopped?.kind === "failed";
			const heldVars = held
				? {
						account: held.account,
						project: held.project ?? t("automations.project"),
					}
				: undefined;
			const error =
				stopped && held && heldVars
					? groupDetail &&
						(held.reason === "outside_group" ||
							held.reason === "project_accounts")
						? groupDetail
						: groupDetail
							? `${t(HELD_HANDOFF_TEXT[held.reason], heldVars)} ${groupDetail}`
							: t(HELD_HANDOFF_TEXT[held.reason], heldVars)
					: stopped && groupDetail
						? `${groupDetail} ${t("agents.recovery.chooseAccountToContinue")}`
						: t(
								recovery.stopped?.kind === "exhausted"
									? "agents.recovery.exhausted"
									: "agents.recovery.failed",
							);
			return {
				view: {
					kind: "failed",
					decision,
					error,
				},
				requestHandoff,
				providerMove: offer,
				providerMoveFailure,
				requestProviderMove,
			};
		}
	}
	return {
		view,
		requestHandoff,
		providerMove: moving ?? (handled ? undefined : offer),
		providerMoveFailure,
		requestProviderMove,
	};
}
