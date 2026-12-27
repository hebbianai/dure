import { useEffect, useMemo, useRef } from "react";
import { create } from "zustand";
import type { LatestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import { failureLimitOf } from "@/lib/agents/chat/failureLimit";
import { type FailureLimit, stoppedAtLimit } from "@/lib/agents/chat/turnFailureReason";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { usageRecent } from "@/lib/ipc";
import { useClockValue } from "@/components/spaces/useNowTick";
import { accountUsageObservations } from "@/lib/usage/accountUsageObservations";
import type { Provider } from "@/types";

/** How often a card reads again which groups of models have room. */
const ROOM_READ_MS = 5 * 60_000;

/** The limit each failure was first seen to reach, for every view of it: one
 * that opens later may find the agent on another account or model. */
const useKnownLimits = create<Record<string, { readonly credentialId: string | undefined; readonly limit: FailureLimit } | undefined>>(
	() => ({}),
);
const REMEMBERED_LIMITS = 64;

/** The limit `failure` reached, for every surface that says why the turn
 * stopped (#4493). Once known it stays that failure's: the agent may already run on another account or model. */
export function useFailureLimit({
	provider,
	currentCredentialId: runsOn,
	model,
	pool,
	failure,
	fallbackResetAtMs,
}: {
	readonly provider: Provider;
	readonly currentCredentialId: string | undefined;
	/** The model the agent runs, none while it isn't known. */
	readonly model: string | null | undefined;
	readonly pool: readonly AccountChoice[];
	readonly failure: LatestTurnFailure | undefined;
	/** Reset time the backend already reported for this episode, used when
	 * the local usage reading lacks one (#4592). */
	readonly fallbackResetAtMs?: number;
}): FailureLimit | undefined {
	const stopped = failure && stoppedAtLimit(failure.reason) ? failure : undefined;
	const reason = stopped?.reason;
	const failedAtMs = stopped?.createdAtMs;
	const key = stopped && JSON.stringify([provider, stopped.itemId, stopped.createdAtMs]);
	const known = useKnownLimits((limits) => (key === undefined ? undefined : limits[key]));
	const words = stopped?.cause?.words;
	// The login the turn failed on, where its backend says so.
	const login = stopped?.login;
	const currentCredentialId = !login ? runsOn : login.provider === provider ? login.credentialId : undefined;
	const current = pool.find((account) => account.id === currentCredentialId);
	const currentRef = useRef(current);
	currentRef.current = current;
	const reading = current?.reading;
	// Which groups have room changes while the card stands.
	const grouped = known?.limit.groups !== undefined;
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
					const keep = (value: NonNullable<typeof before>) => ({
						...Object.fromEntries(Object.entries(limits).slice(1 - REMEMBERED_LIMITS)),
						[key]: value,
					});
					const sameLogin = (before?.credentialId ?? currentCredentialId) === currentCredentialId;
					// The same limit, read since: now with when it resets.
					const since = before?.limit.resetsAtMs === undefined && before?.limit.model === limit?.model;
					if (limit && (!before || (sameLogin && since)))
						return keep({ credentialId: currentCredentialId, limit });
					if (!before?.limit.groups) return limits;
					// Room is only what this login's reading shows now.
					const groups = (sameLogin && limit?.groups) || { ...before.limit.groups, withRoom: [] };
					return keep({ ...before, limit: { ...before.limit, groups } });
				}, true);
			});
		return () => {
			shown = false;
		};
	}, [key, reason, failedAtMs, words, provider, currentCredentialId, model, reading, roomRead]);
	const knownLimit = known?.limit;
	const resetsAtMs = knownLimit?.resetsAtMs ?? (stopped ? fallbackResetAtMs : undefined);
	// A reset that has passed no longer says when the agent can go on.
	const passed = useClockValue((now) => resetsAtMs !== undefined && now >= resetsAtMs, resetsAtMs !== undefined);
	// Another login's room is not what the agent runs on now.
	const moved = currentCredentialId !== runsOn;
	return useMemo(() => {
		const effectiveReset = passed ? undefined : resetsAtMs;
		if (!knownLimit && effectiveReset === undefined) return undefined;
		return {
			...knownLimit,
			...(moved && knownLimit?.groups && { groups: { ...knownLimit.groups, withRoom: [] } }),
			resetsAtMs: effectiveReset,
		};
	}, [knownLimit, resetsAtMs, passed, moved]);
}
