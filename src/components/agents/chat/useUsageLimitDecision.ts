import {
	useCallback,
	useEffect,
	useRef,
	useState,
	useSyncExternalStore,
} from "react";
import type { RecoveryObservation } from "@/lib/agents/accountRecoveryContract";
import type { LatestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import {
	modelNamedInLimit,
	stoppedAtLimit,
	type TurnFailureReason,
} from "@/lib/agents/chat/turnFailureReason";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import {
	DEFAULT_FRESH_WITHIN_SEC,
	decideUsageLimitHandoff,
	observationAfterReportedLimit,
	type UsageLimitHandoffDecision,
} from "@/lib/agents/usageLimitHandoffPolicy";
import { usageLimitHandoffState } from "@/lib/agents/usageLimitHandoffState";
import { usageRecent } from "@/lib/ipc";
import { accountUsageObservations } from "@/lib/usage/accountUsageObservations";
import type { Provider } from "@/types";

const CREDENTIAL_REASONS: ReadonlySet<TurnFailureReason> = new Set([
	"usage_limit",
	"rate_limit",
	"authentication_failed",
]);

/** Accounts the provider itself reported at their limit, keyed
 * `<provider>:<credentialId>`, valued by when. Outranks an older poll so a
 * pane never hops back onto the account it just left. */
const reportedLimitAtSec = new Map<string, number>();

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

/** An account that is signed out has no room to go on in. */
const signedInAccounts = (pool: readonly AccountChoice[]) =>
	pool.filter((account) => account.reading?.signedIn !== false);

/** Whether the backend's own recovery answers the failure now: it neither
 * stopped, nor failed, nor waits for the same account's reset. */
export function recoveryAnswers(
	recovery: RecoveryObservation | null | undefined,
): boolean {
	return (
		!!recovery &&
		!recovery.stopped &&
		recovery.turnState !== "failed" &&
		(recovery.resumeAtMs === undefined || recovery.turnState !== null)
	);
}

/** What answered the turn of `agentId` that failed at `failedAtMs`, from any
 * surface of this window. */
export function useUsageLimitEpisode(agentId: string, failedAtMs: number | undefined) {
	useSyncExternalStore(
		usageLimitHandoffState.subscribe,
		usageLimitHandoffState.revision,
		usageLimitHandoffState.revision,
	);
	return failedAtMs === undefined
		? undefined
		: usageLimitHandoffState.read(agentId, failedAtMs);
}

/** Which account a turn that failed on its account can go on with, and what
 * already answered that failure. An Agent's pane and its conversation in Work
 * both offer this choice, so they name the same account. */
export function useUsageLimitDecision({
	agentId,
	provider,
	currentCredentialId,
	model,
	pool,
	failure,
	moveTo,
}: {
	readonly agentId: string;
	readonly provider: Provider;
	readonly currentCredentialId: string | undefined;
	/** The model the agent runs, none while it isn't known. */
	readonly model: string | null | undefined;
	readonly pool: readonly AccountChoice[];
	readonly failure: LatestTurnFailure | undefined;
	/** The provider this agent can go on with and its logins; none where it
	 * can't. */
	readonly moveTo?: {
		readonly provider: Provider;
		readonly pool: readonly AccountChoice[];
	};
}) {
	const [decision, setDecision] = useState<UsageLimitHandoffDecision>();
	const [move, setMove] = useState<ProviderMoveOffer>();
	// Kept for its failure: the sentence stays while the agent moves on.
	const [observedLimit, setObservedLimit] = useState<{ itemId: string; model: string }>();
	const signedIn = signedInAccounts(pool);
	const poolRef = useRef(signedIn);
	poolRef.current = signedIn;
	const moveProvider = moveTo?.provider;
	const movePool = signedInAccounts(moveTo?.pool ?? []);
	const movePoolRef = useRef(movePool);
	movePoolRef.current = movePool;
	const credentialFailure =
		failure && CREDENTIAL_REASONS.has(failure.reason) ? failure : undefined;
	const episode = useUsageLimitEpisode(agentId, credentialFailure?.createdAtMs);
	const handled = episode !== undefined && episode.result.kind !== "failed";
	const failureItemId = handled ? undefined : credentialFailure?.itemId;
	const failureReason = credentialFailure?.reason;
	const failureCreatedAtMs = credentialFailure?.createdAtMs;
	const poolKey = signedIn.map((account) => account.id).join(",");
	const movePoolKey = movePool.map((account) => account.id).join(",");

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
					model,
				).map((observation) => {
					const reportedAt = reportedLimitAtSec.get(
						`${provider}:${observation.credentialId}`,
					);
					return reportedAt !== undefined &&
						nowSec - reportedAt <= DEFAULT_FRESH_WITHIN_SEC
						? observationAfterReportedLimit(observation, reportedAt)
						: observation;
				});
				const limited = observations.find(
					({ credentialId }) => credentialId === currentCredentialId,
				)?.modelLimit;
				if (limited) setObservedLimit({ itemId: failureItemId, model: limited });
				const next = decideUsageLimitHandoff({
					currentCredentialId,
					pool: currentPool,
					observations,
					nowSec,
				});
				setDecision(next);
				// Every account of this provider at its limit: the same choice
				// among the other provider's logins, none of them current.
				const others = movePoolRef.current;
				if (next.kind !== "refused" || !moveProvider || !stoppedAtLimit(failureReason))
					return;
				const across = decideUsageLimitHandoff({
					currentCredentialId: undefined,
					pool: others,
					observations: accountUsageObservations(
						moveProvider,
						report,
						others,
						nowSec,
					),
					nowSec,
				});
				if (across.kind === "handoff") {
					setMove({
						provider: moveProvider,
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
		model,
		poolKey,
		failureItemId,
		failureReason,
		failureCreatedAtMs,
		moveProvider,
		movePoolKey,
	]);

	/** Drops the choice once it was acted on. */
	const clear = useCallback(() => {
		setDecision(undefined);
		setMove(undefined);
	}, []);
	const limitedModel =
		credentialFailure && stoppedAtLimit(credentialFailure.reason)
			? observedLimit?.itemId === credentialFailure.itemId
				? observedLimit.model
				: modelNamedInLimit(credentialFailure.cause?.words)
			: undefined;
	return {
		credentialFailure,
		episode,
		decision,
		move,
		/** The one model whose own limit the failed turn reached. */
		limitedModel,
		clear,
	};
}
