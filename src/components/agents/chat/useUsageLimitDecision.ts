import {
	useCallback,
	useEffect,
	useRef,
	useState,
	useSyncExternalStore,
} from "react";
import type { RecoveryObservation } from "@/lib/agents/accountRecoveryContract";
import { accountChoiceLabel } from "@/lib/agents/agentAccountChoices";
import type { LatestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import {
	limitedThisModelOnly,
	stoppedAtLimit,
	type TurnFailureReason,
} from "@/lib/agents/chat/turnFailureReason";
import { type AccountChoice, accountOfLoginId } from "@/lib/agents/registeredLoginAccounts";
import {
	DEFAULT_FRESH_WITHIN_SEC,
	decideUsageLimitHandoff,
	observationAfterReportedLimit,
	type UsageLimitHandoffDecision,
} from "@/lib/agents/usageLimitHandoffPolicy";
import { usageLimitHandoffState } from "@/lib/agents/usageLimitHandoffState";
import { usageRecent } from "@/lib/ipc";
import { limitMoveSuggestion } from "@/lib/ipc/limitMoveSuggestion";
import { accountUsageObservations } from "@/lib/usage/accountUsageObservations";
import { quotaGroupForModel, shareQuota } from "@/lib/usage/quotaGroup";
import type { Provider } from "@/types";

const CREDENTIAL_REASONS: ReadonlySet<TurnFailureReason> = new Set([
	"usage_limit",
	"rate_limit",
	"authentication_failed",
]);

/** Limits the provider itself reported, by login
 * (`<provider>:<credentialId>`), then by the model that hit it, or `null` for
 * every model, valued by when. Outranks an older poll so a pane never hops
 * back onto the account it just left. */
const reportedLimits = new Map<string, Map<string | null, number>>();

/** The login each agent's latest failure was first seen on: the limit it
 * reports is that login's, also once the agent runs on another (#2662). Where
 * the backend names the login that failed, that one counts (#4493): this map
 * forgets on a reload. Its `model` is the first one known since;
 * `undefined` until then. */
const failureLogins = new Map<
	string,
	{
		readonly failureAtMs: number;
		readonly login: string;
		readonly model: string | null | undefined;
	}
>();

/** The limit of `login` reported at `at` was the one of `model`, not the
 * whole account's. Another agent's stop may have been noted there since. */
function keepToModel(login: string, model: string, at: number): void {
	const times = reportedLimits.get(login) ?? new Map<string | null, number>();
	if (times.get(null) === at) times.delete(null);
	reportedLimits.set(login, times.set(model, Math.max(at, times.get(model) ?? 0)));
}

/** When the provider last reported a limit of `login` that also stops
 * `model`: any, or one its quota shares (#1925). */
function reportedLimitAt(
	login: string,
	model: string | null | undefined,
	groups: readonly string[],
): number | undefined {
	const times = [...(reportedLimits.get(login) ?? [])]
		.filter(([limited]) => limited === null || (model && shareQuota(limited, model, groups)))
		.map(([, at]) => at);
	return times.length > 0 ? Math.max(...times) : undefined;
}

/** Another provider's login a stop at the limit can go on with, as the same
 * agent (#2857): offered only when no account of the agent's own provider
 * has room. */
export interface ProviderMoveOffer {
	readonly provider: Provider;
	readonly targetCredentialId: string;
	readonly targetName: string;
	/** The login before it couldn't take the agent, so the offer names this
	 * one. */
	readonly named?: true;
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
	backendProfileId,
	provider,
	currentCredentialId,
	model,
	pool,
	failure,
	moveTo,
}: {
	readonly agentId: string;
	/** The agent's backend, which says which account comes first. */
	readonly backendProfileId?: string;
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
	const signedIn = signedInAccounts(pool);
	const poolRef = useRef(signedIn);
	poolRef.current = signedIn;
	const moveProvider = moveTo?.provider;
	const credentialFailure =
		failure && CREDENTIAL_REASONS.has(failure.reason) ? failure : undefined;
	const episode = useUsageLimitEpisode(agentId, credentialFailure?.createdAtMs);
	const refused = (episode?.refused ?? []).filter((login) => login.provider === moveProvider);
	const movePool = signedInAccounts(moveTo?.pool ?? []).filter(
		({ id }) => !refused.some((login) => login.credentialId === id),
	);
	const movePoolRef = useRef(movePool);
	movePoolRef.current = movePool;
	const anotherLogin = refused.length > 0;
	const handled = episode !== undefined && episode.result.kind !== "failed";
	// A move that ended in an error and got there after all, by itself or by
	// the person's hand, answers its failure then (#2662). Any surface of the
	// agent that sees it there says so, its pane or its card in Work (#4493),
	// whichever pressed it, and also when the agent got there before the
	// error came back.
	const endedInError = episode?.result.kind === "failed";
	useEffect(() => {
		if (!endedInError || currentCredentialId === undefined) return;
		usageLimitHandoffState.arrived(agentId, {
			provider,
			credentialId: currentCredentialId,
		});
	}, [agentId, provider, currentCredentialId, endedInError]);
	const failureItemId = handled ? undefined : credentialFailure?.itemId;
	const failureReason = credentialFailure?.reason;
	const failureCreatedAtMs = credentialFailure?.createdAtMs;
	const failedProvider = credentialFailure?.login?.provider;
	const failedCredentialId = credentialFailure?.login?.credentialId;
	const ofThisModel = credentialFailure !== undefined && limitedThisModelOnly(credentialFailure);
	const poolKey = signedIn.map((account) => account.id).join(",");
	const movePoolKey = movePool.map((account) => `${account.id}${account.blocked ? "!" : ""}`).join(",");

	useEffect(() => {
		// A new episode (or none) invalidates the previous decision at once,
		// so the banner never offers the account the pane is already on.
		setDecision(undefined);
		setMove(undefined);
		if (failureItemId === undefined || failureReason === undefined) return;
		if (failureCreatedAtMs !== undefined && stoppedAtLimit(failureReason)) {
			// An actual limit failure outranks an older usage reading.
			const seen = failureLogins.get(agentId);
			const first = seen?.failureAtMs === failureCreatedAtMs ? seen : undefined;
			const login = failedProvider
				? failedCredentialId && `${failedProvider}:${failedCredentialId}`
				: (first?.login ??
					(currentCredentialId && `${provider}:${currentCredentialId}`));
			if (login) {
				const limited = first?.model ?? (ofThisModel ? (model ?? undefined) : null);
				// The cause can be read after its failure: what then counted as the
				// whole account's limit was this model's. The agent may go on with
				// another model since, which this stop says nothing of.
				const at = failureCreatedAtMs / 1000;
				if (ofThisModel && limited) keepToModel(login, limited, at);
				failureLogins.set(agentId, { failureAtMs: failureCreatedAtMs, login, model: limited });
				if (limited !== undefined) {
					const times = reportedLimits.get(login) ?? new Map<string | null, number>();
					reportedLimits.set(login, times.set(limited, at));
				}
			}
		}
		let current = true;
		const suggestion = backendProfileId
			? limitMoveSuggestion(
					backendProfileId,
					agentId,
					JSON.stringify([failureItemId, currentCredentialId, poolKey]),
				)
			: null;
		void Promise.all([usageRecent(5).catch(() => undefined), suggestion])
			.then(([report, suggested]) => {
				if (!current) return;
				const nowSec = Date.now() / 1000;
				const currentPool = poolRef.current;
				const read = accountUsageObservations(
					provider,
					report,
					currentPool,
					nowSec,
					model,
				);
				// An account not read yet has the groups its provider's others name.
				const groups = [...new Set(read.flatMap((account) => account.groups?.names ?? []))];
				// A login with limits per group has no other (#4621).
				const stop = failureLogins.get(agentId);
				if (
					stop?.model === null &&
					stop.failureAtMs === failureCreatedAtMs &&
					model &&
					quotaGroupForModel(model, groups) !== null
				) {
					keepToModel(stop.login, model, stop.failureAtMs / 1000);
					failureLogins.set(agentId, { ...stop, model });
				}
				const observations = read.map((observation) => {
					const reportedAt = reportedLimitAt(
						`${provider}:${observation.credentialId}`,
						model,
						groups,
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
					suggestedCredentialId:
						suggested?.providerId === provider
							? accountOfLoginId(currentPool, suggested.referenceId)?.id
							: undefined,
				});
				setDecision(next);
				// Every account of this provider at its limit: the same choice
				// among the other provider's logins, none of them current.
				const others = movePoolRef.current;
				if (next.kind !== "refused" || !moveProvider || !stoppedAtLimit(failureReason))
					return;
				const withRoom = (among: readonly AccountChoice[]) => {
					const across = decideUsageLimitHandoff({
						currentCredentialId: undefined,
						pool: among,
						observations: accountUsageObservations(moveProvider, report, among, nowSec),
						nowSec,
					});
					return across.kind === "handoff"
						? among.find(({ id }) => id === across.targetCredentialId)
						: undefined;
				};
				// One whose folder was last read to hold its own files comes after
				// every other with room. It is still offered: its person may have
				// cleaned the folder, and the backend looks before anything stops.
				const target = withRoom(others.filter((account) => !account.blocked)) ?? withRoom(others);
				if (target) {
					setMove({
						provider: moveProvider,
						targetCredentialId: target.id,
						targetName: accountChoiceLabel(target),
						...(anotherLogin && { named: true }),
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
		backendProfileId,
		provider,
		currentCredentialId,
		model,
		poolKey,
		failureItemId,
		failureReason,
		failureCreatedAtMs,
		failedProvider,
		failedCredentialId,
		ofThisModel,
		moveProvider,
		movePoolKey,
		anotherLogin,
	]);

	/** Drops the choice once it was acted on. */
	const clear = useCallback(() => {
		setDecision(undefined);
		setMove(undefined);
	}, []);
	return { credentialFailure, episode, decision, move, clear };
}
