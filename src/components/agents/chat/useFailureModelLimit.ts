import { useEffect, useRef, useState } from "react";
import type { LatestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import { modelLimitOf } from "@/lib/agents/chat/modelLimit";
import { stoppedAtLimit } from "@/lib/agents/chat/turnFailureReason";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { usageRecent } from "@/lib/ipc";
import { accountUsageObservations } from "@/lib/usage/accountUsageObservations";
import type { Provider } from "@/types";

/** The one model whose own limit `failure` reached, for every surface that
 * says why the turn stopped (#4493). Once known it stays that failure's: the
 * agent may already run on another account or model. */
export function useFailureModelLimit({
	provider,
	currentCredentialId,
	model,
	pool,
	failure,
}: {
	readonly provider: Provider;
	readonly currentCredentialId: string | undefined;
	/** The model the agent runs, none while it isn't known. */
	readonly model: string | null | undefined;
	readonly pool: readonly AccountChoice[];
	readonly failure: LatestTurnFailure | undefined;
}): string | undefined {
	const [known, setKnown] = useState<{ itemId: string; model: string }>();
	const stopped = failure && stoppedAtLimit(failure.reason) ? failure : undefined;
	const itemId = stopped?.itemId;
	const words = stopped?.cause?.words;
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
				const [observed] = account
					? accountUsageObservations(provider, report, [account], Date.now() / 1000, model)
					: [];
				const limited = modelLimitOf({ words, model, observed });
				if (limited === undefined) return;
				setKnown((before) =>
					before?.itemId === itemId ? before : { itemId, model: limited },
				);
			});
		return () => {
			shown = false;
		};
	}, [itemId, words, provider, currentCredentialId, model, reading]);
	return known && known.itemId === itemId ? known.model : undefined;
}
