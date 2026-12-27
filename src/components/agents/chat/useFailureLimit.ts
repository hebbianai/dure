import { useEffect, useMemo, useRef } from "react";
import { create } from "zustand";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { LatestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import { failureLimitOf } from "@/lib/agents/chat/failureLimit";
import { type FailureLimit, stoppedAtLimit } from "@/lib/agents/chat/turnFailureReason";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { usageRecent } from "@/lib/ipc";
import { useClockValue } from "@/components/spaces/useNowTick";
import { accountUsageObservations } from "@/lib/usage/accountUsageObservations";
import { useStore } from "@/store";
import type { Provider } from "@/types";

/** How often a card reads again which groups of models have room. */
const ROOM_READ_MS = 5 * 60_000;

interface KnownLimit {
	readonly credentialId?: string;
	readonly limit?: FailureLimit;
	/** When it resets, as the agent's backend last said. No reading here takes
	 * its place, also while the backend can't be asked. */
	readonly backendResetAtMs?: number;
	/** The account the agent ran on when a view first showed the failure, for one
	 * whose backend doesn't say which it failed on: null is the default login. */
	readonly seenOn?: string | null;
}

/** The limit each failure was first seen to reach, for every view of it: one
 * that opens later may find the agent on another account or model. */
const useKnownLimits = create<Record<string, KnownLimit | undefined>>(() => ({}));
const REMEMBERED_LIMITS = 64;

const remember = (limits: Record<string, KnownLimit | undefined>, key: string, value: KnownLimit) => ({
	...Object.fromEntries(Object.entries(limits).slice(1 - REMEMBERED_LIMITS)),
	[key]: value,
});

/** The limit `failure` reached, for every surface that says why the turn
 * stopped (#4493). Once known it stays that failure's: the agent may already run on another account or model.
 * When it resets is the backend's to say, as on the phone, and stays what it
 * last said while the agent stays on that account (#4740); one that hasn't
 * leaves it to the usage read here. */
export function useFailureLimit({
	agentId,
	provider,
	currentCredentialId: runsOn,
	model,
	pool,
	failure,
	terminalResetAtMs,
}: {
	readonly agentId: string;
	readonly provider: Provider;
	readonly currentCredentialId: string | undefined;
	/** The model the agent runs, none while it isn't known. */
	readonly model: string | null | undefined;
	readonly pool: readonly AccountChoice[];
	readonly failure: LatestTurnFailure | undefined;
	/** When the backend says the limit of a terminal agent's episode resets
	 * (#4592). A Chat's is read here, by the failed item it is listed with. */
	readonly terminalResetAtMs?: number;
}): FailureLimit | undefined {
	const stopped = failure && stoppedAtLimit(failure.reason) ? failure : undefined;
	const reason = stopped?.reason;
	const failedAtMs = stopped?.createdAtMs;
	const key = stopped && JSON.stringify([provider, stopped.itemId, stopped.createdAtMs]);
	const known = useKnownLimits((limits) => (key === undefined ? undefined : limits[key]));
	// The backend's list is read every so often, so it may still name an
	// earlier failure of the agent.
	const chatResetAtMs = useAgentAttention(({ chatLimits }) => {
		const listed = chatLimits[agentId];
		return stopped && listed?.attentionId === stopped.itemId ? listed.resetsAtMs : undefined;
	});
	const backendResetAtMs = stopped && (chatResetAtMs ?? terminalResetAtMs);
	const words = stopped?.cause?.words;
	// The login the turn failed on, where its backend says so.
	const login = stopped?.login;
	const currentCredentialId = !login ? runsOn : login.provider === provider ? login.credentialId : undefined;
	useEffect(() => {
		if (key === undefined || backendResetAtMs === undefined) return;
		useKnownLimits.setState(
			(limits) =>
				limits[key]?.backendResetAtMs === backendResetAtMs
					? limits
					: remember(limits, key, { ...limits[key], backendResetAtMs }),
			true,
		);
	}, [key, backendResetAtMs]);
	const current = pool.find((account) => account.id === currentCredentialId);
	const onDefault = useStore(
		({ agents }) => agents.find(({ id }) => id === agentId)?.executionProfile?.kind === "provider_default",
	);
	// An ID the pool doesn't list may be another name of a login it lists later.
	const seenOn = login ? undefined : onDefault ? null : current?.id;
	useEffect(() => {
		if (key === undefined || seenOn === undefined) return;
		useKnownLimits.setState(
			(limits) =>
				limits[key]?.seenOn === undefined ? remember(limits, key, { ...limits[key], seenOn }) : limits,
			true,
		);
	}, [key, seenOn]);
	const currentRef = useRef(current);
	currentRef.current = current;
	const reading = current?.reading;
	// Which groups have room changes while the card stands.
	const grouped = known?.limit?.groups !== undefined;
	const roomRead = useClockValue((now) => (grouped ? Math.floor(now / ROOM_READ_MS) : 0), grouped);
	useEffect(() => {
		if (key === undefined || reason === undefined) return;
		let shown = true;
		void usageRecent(5)
			.catch(() => undefined)
			.then((report) => {
				if (!shown) return;
				const account = currentRef.current;
				const limitOf = (ran: string | null | undefined) =>
					failureLimitOf({
						reason,
						words,
						model: ran,
						failedAtMs,
						observed: account
							? accountUsageObservations(provider, report, [account], Date.now() / 1000, ran)[0]
							: undefined,
					});
				const first = limitOf(model);
				// The provider named the model of an agent whose own isn't known:
				// that model's window says when it resets.
				const limit =
					first?.model !== undefined && first.resetsAtMs === undefined
						? (limitOf(first.model) ?? first)
						: first;
				useKnownLimits.setState((limits) => {
					const before = limits[key];
					const sameLogin = (before?.credentialId ?? currentCredentialId) === currentCredentialId;
					// The same limit, read since: now with when it resets.
					const since = before?.limit?.resetsAtMs === undefined && before?.limit?.model === limit?.model;
					if (limit && (!before?.limit || (sameLogin && since)))
						return remember(limits, key, { ...before, credentialId: currentCredentialId, limit });
					if (!before?.limit?.groups) return limits;
					// Room is only what this login's reading shows now.
					const groups = (sameLogin && limit?.groups) || { ...before.limit.groups, withRoom: [] };
					return remember(limits, key, { ...before, limit: { ...before.limit, groups } });
				}, true);
			});
		return () => {
			shown = false;
		};
	}, [key, reason, failedAtMs, words, provider, currentCredentialId, model, reading, roomRead]);
	const knownLimit = known?.limit;
	const resetsAtMs = backendResetAtMs ?? known?.backendResetAtMs ?? knownLimit?.resetsAtMs;
	// A reset that has passed no longer says when the agent can go on.
	const passed = useClockValue((now) => resetsAtMs !== undefined && now >= resetsAtMs, resetsAtMs !== undefined);
	// Another login's room is not what the agent runs on now, nor does it wait
	// for that login's reset.
	const failedOn = login ? (currentCredentialId ?? null) : known?.seenOn;
	const nowOn = onDefault ? null : runsOn;
	const moved = failedOn !== undefined && nowOn !== undefined && failedOn !== nowOn;
	return useMemo(() => {
		const effectiveReset = passed || moved ? undefined : resetsAtMs;
		if (!knownLimit && effectiveReset === undefined) return undefined;
		return {
			...knownLimit,
			...(moved && knownLimit?.groups && { groups: { ...knownLimit.groups, withRoom: [] } }),
			resetsAtMs: effectiveReset,
		};
	}, [knownLimit, resetsAtMs, passed, moved]);
}
