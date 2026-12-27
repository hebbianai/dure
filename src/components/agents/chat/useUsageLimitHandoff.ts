import {
	useCallback,
	useEffect,
	useRef,
	useState,
	useSyncExternalStore,
} from "react";
import type {
	RecoveryHold,
	RecoveryObservation,
} from "@/lib/agents/accountRecoveryContract";
import {
	AccountSwitchFailure,
	isSwitchNotFailed,
} from "@/lib/agents/accountSwitchFailure";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import type { AgentCredentialTransitionResult } from "@/lib/agents/agentCredentialTransition";
import type { LatestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import {
	stoppedAtLimit,
	type TurnFailureReason,
} from "@/lib/agents/chat/turnFailureReason";
import {
	DEFAULT_FRESH_WITHIN_SEC,
	decideUsageLimitHandoff,
	observationAfterReportedLimit,
	type UsageLimitHandoffDecision,
} from "@/lib/agents/usageLimitHandoffPolicy";
import { usageLimitHandoffState } from "@/lib/agents/usageLimitHandoffState";
import { t } from "@/lib/i18n";
import { usageRecent } from "@/lib/ipc";
import { dureBackendRefusedForGood } from "@/lib/ipc/dureBackend";
import { accountUsageObservations } from "@/lib/usage/accountUsageObservations";
import type { Provider } from "@/types";

const CREDENTIAL_REASONS: ReadonlySet<TurnFailureReason> = new Set([
	"usage_limit",
	"rate_limit",
	"authentication_failed",
]);

/** Why recovery kept the conversation on its account, as the handoff's error
 * says it. */
const HELD_HANDOFF_TEXT: Readonly<Record<RecoveryHold, string>> = {
	pinned: "agents.recovery.heldPinned",
	unlisted: "agents.recovery.heldUnlisted",
	other_organization: "agents.recovery.heldOtherOrganization",
};

/** Accounts the provider itself reported at their limit, keyed
 * `<provider>:<credentialId>`, valued by when. Outranks an older poll so a
 * pane never hops back onto the account it just left. */
const reportedLimitAtSec = new Map<string, number>();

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

/** Another provider's login a stop at the limit can go on with, as the same
 * agent (#2857): offered only when no account of the agent's own provider
 * has room. */
export interface ProviderMoveOffer {
	readonly provider: Provider;
	readonly targetCredentialId: string;
	readonly targetName: string;
	/** The person pressed it and its receipt hasn't come back yet. */
	readonly moving?: true;
}

/** The person's press on a move, kept for the failure it answered: while it
 * moves, and why it didn't once it failed. */
interface ProviderMovePress {
	readonly offer: ProviderMoveOffer;
	readonly failureAtMs: number;
	readonly error?: string;
	/** Refused in a way another press can't change, such as the
	 * organization rule: the offer doesn't come back for this failure. */
	readonly final?: boolean;
	/** False while the move may still go ahead: under way, or not learnt
	 * in time (#2662). */
	readonly failed?: boolean;
}

/** Where a press that didn't answer its failure asked to move the agent. */
interface AwaitedArrival {
	readonly failureAtMs: number;
	readonly provider: Provider;
	readonly credentialId: string;
}

/** Manual account suggestions and the backend's observed automatic outcome.
 * Mounting a conversation never changes its account or sends retained input. */
export function useUsageLimitHandoff({
	agentId,
	provider,
	recovery,
	accountMovesLocked,
	currentCredentialId,
	pool,
	failure,
	performAccountSwitch,
	held,
	moveTo,
}: {
	readonly agentId: string;
	readonly provider: Provider;
	readonly recovery?: RecoveryObservation | null;
	/** Why the backend's recovery keeps the conversation on its own account,
	 * and that account's name; a stop then says so instead of "no account". */
	readonly held?: {
		readonly reason: RecoveryHold;
		readonly account: string;
	};
	/** The toolbar switcher's own disabled predicate; while true the pane
	 * neither offers nor performs an account move. */
	readonly accountMovesLocked: boolean;
	readonly currentCredentialId: string | undefined;
	readonly pool: readonly AccountChoice[];
	readonly failure: LatestTurnFailure | undefined;
	readonly performAccountSwitch: (
		credentialId: string,
	) => Promise<AgentCredentialTransitionResult>;
	/** The provider this agent can go on with and its logins, and the move
	 * there; none where it can't. */
	readonly moveTo?: {
		readonly provider: Provider;
		readonly pool: readonly AccountChoice[];
		readonly perform: (
			credentialId: string,
		) => Promise<AgentCredentialTransitionResult>;
	};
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
	useSyncExternalStore(
		usageLimitHandoffState.subscribe,
		usageLimitHandoffState.revision,
		usageLimitHandoffState.revision,
	);
	const [decision, setDecision] = useState<UsageLimitHandoffDecision>();
	const [move, setMove] = useState<ProviderMoveOffer>();
	const [press, setPress] = useState<ProviderMovePress>();
	const [awaiting, setAwaiting] = useState<AwaitedArrival>();
	const switchRef = useRef(performAccountSwitch);
	switchRef.current = performAccountSwitch;
	const moveToRef = useRef(moveTo);
	moveToRef.current = moveTo;
	const poolRef = useRef(pool);
	poolRef.current = pool;
	const failureRef = useRef(failure);
	failureRef.current = failure;
	const credentialFailure =
		failure && CREDENTIAL_REASONS.has(failure.reason) ? failure : undefined;
	const episode = credentialFailure
		? usageLimitHandoffState.read(agentId, credentialFailure.createdAtMs)
		: undefined;
	const handled = episode !== undefined && episode.result.kind !== "failed";
	const failureItemId = handled ? undefined : credentialFailure?.itemId;
	const failureReason = credentialFailure?.reason;
	const failureCreatedAtMs = credentialFailure?.createdAtMs;
	const poolKey = pool.map((account) => account.id).join(",");
	const moveProvider = moveTo?.provider;
	const movePoolKey = moveTo?.pool.map((account) => account.id).join(",");

	useEffect(() => {
		// A new episode (or none) invalidates the previous decision at once,
		// so the banner never offers the account the pane is already on.
		setDecision(undefined);
		setMove(undefined);
		if (failureItemId === undefined || failureReason === undefined) return;
		if (
			currentCredentialId !== undefined &&
			failureCreatedAtMs !== undefined &&
			stoppedAtLimit(failureReason)
		) {
			// An actual limit failure outranks an older usage reading.
			reportedLimitAtSec.set(
				`${provider}:${currentCredentialId}`,
				failureCreatedAtMs / 1000,
			);
		}
		let current = true;
		void usageRecent(5)
			.catch(() => undefined)
			.then((report) => {
				if (!current) return;
				const nowSec = Date.now() / 1000;
				const currentPool = poolRef.current;
				const observations = accountUsageObservations(
					provider,
					report,
					currentPool,
					nowSec,
				).map((observation) => {
					const reportedAt = reportedLimitAtSec.get(
						`${provider}:${observation.credentialId}`,
					);
					return reportedAt !== undefined &&
						nowSec - reportedAt <= DEFAULT_FRESH_WITHIN_SEC
						? observationAfterReportedLimit(observation, reportedAt)
						: observation;
				});
				const next = decideUsageLimitHandoff({
					currentCredentialId,
					pool: currentPool,
					observations,
					nowSec,
				});
				setDecision(next);
				// Every account of this provider at its limit: the same choice
				// among the other provider's logins, none of them current.
				const other = moveToRef.current;
				if (next.kind !== "refused" || !other || !stoppedAtLimit(failureReason))
					return;
				const across = decideUsageLimitHandoff({
					currentCredentialId: undefined,
					pool: other.pool,
					observations: accountUsageObservations(
						other.provider,
						report,
						other.pool,
						nowSec,
					),
					nowSec,
				});
				if (across.kind === "handoff") {
					setMove({
						provider: other.provider,
						targetCredentialId: across.targetCredentialId,
						targetName: across.targetName,
					});
				}
			})
			.catch(() => {
				if (current) {
					setDecision(undefined);
					setMove(undefined);
				}
			});
		return () => {
			current = false;
		};
	}, [
		agentId,
		provider,
		currentCredentialId,
		poolKey,
		failureItemId,
		failureReason,
		failureCreatedAtMs,
		moveProvider,
		movePoolKey,
	]);

	/** Answers the latest failure once, by `perform`, which moves the agent
	 * to `target`: the episode records how, so no other move answers it
	 * again. */
	const answerOnce = useCallback(
		async (
			perform: () => Promise<AgentCredentialTransitionResult>,
			target: Omit<AwaitedArrival, "failureAtMs">,
		) => {
			const latest = failureRef.current;
			if (!latest) throw new Error("handoff_undecided");
			const attempt = usageLimitHandoffState.begin(agentId, latest.createdAtMs);
			if (!attempt) {
				throw new Error("handoff_already_performed");
			}
			try {
				const result = await perform();
				if (result.kind === "completed")
					usageLimitHandoffState.settle(attempt, {
						kind: "completed",
						continues: result.runtime?.continuesTurnStoppedBy !== undefined,
					});
				setDecision(undefined);
				setMove(undefined);
			} catch (error) {
				usageLimitHandoffState.settle(attempt, {
					kind: "failed",
					error: error instanceof Error ? error.message : String(error),
				});
				// Under way, or not learnt of in time, it may still get there by
				// itself; failed, the person may take it there by hand.
				setAwaiting({ ...target, failureAtMs: latest.createdAtMs });
				throw error;
			}
		},
		[agentId],
	);

	const requestHandoff = useCallback(async () => {
		if (accountMovesLocked || !decision) throw new Error("handoff_undecided");
		if (decision.kind === "refused") {
			throw new Error(
				`handoff_refused:${decision.code}: ${decision.nextAction}`,
			);
		}
		await answerOnce(() => switchRef.current(decision.targetCredentialId), {
			provider,
			credentialId: decision.targetCredentialId,
		});
	}, [answerOnce, decision, accountMovesLocked, provider]);

	const requestProviderMove = useCallback(async () => {
		const other = moveToRef.current;
		const failureAtMs = failureRef.current?.createdAtMs;
		if (
			accountMovesLocked ||
			!move ||
			other?.provider !== move.provider ||
			failureAtMs === undefined
		)
			throw new Error("handoff_undecided");
		setPress({ offer: move, failureAtMs });
		try {
			await answerOnce(() => other.perform(move.targetCredentialId), {
				provider: move.provider,
				credentialId: move.targetCredentialId,
			});
			setPress(undefined);
		} catch (error) {
			setPress({
				offer: move,
				failureAtMs,
				error: error instanceof Error ? error.message : String(error),
				failed: !isSwitchNotFailed(error),
				// A worded refusal of the new login is the backend's to judge. A
				// switch under way finishes by itself, and one Dure couldn't learn
				// of in time may have gone ahead: nothing to press again.
				final:
					isSwitchNotFailed(error) ||
					dureBackendRefusedForGood(
						error instanceof AccountSwitchFailure && error.refusal
							? error.refusal
							: error,
					),
			});
			throw error;
		}
	}, [answerOnce, move, accountMovesLocked]);
	// A move that didn't answer its failure, and got there after all, answers
	// it then, and its line goes (#2662).
	useEffect(() => {
		if (
			!awaiting ||
			awaiting.provider !== provider ||
			awaiting.credentialId !== currentCredentialId
		)
			return;
		usageLimitHandoffState.arrived(agentId, awaiting.failureAtMs);
		setAwaiting(undefined);
		setPress((pressed) =>
			pressed?.failureAtMs === awaiting.failureAtMs ? undefined : pressed,
		);
	}, [agentId, awaiting, provider, currentCredentialId]);
	const pressed =
		press && press.failureAtMs === credentialFailure?.createdAtMs
			? press
			: undefined;
	const providerMoveFailure =
		pressed?.error === undefined
			? undefined
			: {
					provider: pressed.offer.provider,
					error: pressed.error,
					failed: pressed.failed === true,
				};
	// The pressed offer stays on screen while it moves, under its own words.
	const moving: ProviderMoveOffer | undefined =
		pressed && pressed.error === undefined
			? { ...pressed.offer, moving: true }
			: undefined;
	// Only a failure another press may get past (no answer, a busy backend)
	// offers the move again.
	const offer = pressed?.final ? undefined : move;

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
			return {
				view: {
					kind: "failed",
					decision,
					error:
						recovery.stopped?.kind === "exhausted" && held
							? t(HELD_HANDOFF_TEXT[held.reason], { account: held.account })
							: t(
									recovery.stopped?.kind === "exhausted"
										? "agents.recovery.exhausted"
										: "agents.recovery.failed",
								),
				},
				requestHandoff,
				providerMove: offer,
				providerMoveFailure,
				requestProviderMove,
			};
		}
		return {
			view: { kind: "handled", answered: true },
			requestHandoff,
			providerMove: undefined,
			providerMoveFailure: undefined,
			requestProviderMove,
		};
	}
	return {
		view,
		requestHandoff,
		providerMove: moving ?? (handled ? undefined : offer),
		providerMoveFailure,
		requestProviderMove,
	};
}
