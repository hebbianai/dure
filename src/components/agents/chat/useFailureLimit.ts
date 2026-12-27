import { useEffect, useMemo, useRef, useState } from "react";
import type { LatestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import { failureLimitOf } from "@/lib/agents/chat/failureLimit";
import { type FailureLimit, stoppedAtLimit } from "@/lib/agents/chat/turnFailureReason";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { usageRecent } from "@/lib/ipc";
import { useClockValue } from "@/components/spaces/useNowTick";
import { accountUsageObservations } from "@/lib/usage/accountUsageObservations";
import type { Provider } from "@/types";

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
	const [known, setKnown] = useState<{
		itemId: string;
		credentialId: string | undefined;
		limit: FailureLimit;
	}>();
	const stopped = failure && stoppedAtLimit(failure.reason) ? failure : undefined;
	const itemId = stopped?.itemId;
	const words = stopped?.cause?.words;
	// The login the turn failed on, where its backend says so.
	const login = stopped?.login;
	const currentCredentialId = !login ? runsOn : login.provider === provider ? login.credentialId : undefined;
	const current = pool.find((account) => account.id === currentCredentialId);
	const currentRef = useRef(current);
	currentRef.current = current;
	const reading = current?.reading;
	useEffect(() => {
		if (itemId === undefined) return;
		let shown = true;
		void usageRecent(5)
			.catch(() => undefined)
			.then((report) => {
				if (!shown) return;
				const account = currentRef.current;
				const limitOf = (ran: string | null | undefined) =>
					failureLimitOf({
						words,
						model: ran,
						observed: account
							? accountUsageObservations(provider, report, [account], Date.now() / 1000, ran)[0]
							: undefined,
					});
				const first = limitOf(model);
				if (first === undefined) return;
				// The provider named the model of an agent whose own isn't known:
				// that model's window says when it resets.
				const limit =
					first.model !== undefined && first.resetsAtMs === undefined
						? (limitOf(first.model) ?? first)
						: first;
				setKnown((before) =>
					before?.itemId === itemId &&
					// The same limit, read since: now with when it resets.
					!(
						before.limit.resetsAtMs === undefined &&
						before.limit.model === limit.model &&
						(before.credentialId ?? currentCredentialId) === currentCredentialId
					)
						? before
						: { itemId, credentialId: currentCredentialId, limit },
				);
			});
		return () => {
			shown = false;
		};
	}, [itemId, words, provider, currentCredentialId, model, reading]);
	const knownLimit = known && known.itemId === itemId ? known.limit : undefined;
	const resetsAtMs =
		knownLimit?.resetsAtMs ?? (stopped !== undefined ? fallbackResetAtMs : undefined);
	// A reset that has passed no longer says when the agent can go on.
	const passed = useClockValue((now) => resetsAtMs !== undefined && now >= resetsAtMs, resetsAtMs !== undefined);
	return useMemo(() => {
		const effectiveReset = passed ? undefined : resetsAtMs;
		if (!knownLimit && effectiveReset === undefined) return undefined;
		return { ...knownLimit, resetsAtMs: effectiveReset };
	}, [knownLimit, resetsAtMs, passed]);
}
