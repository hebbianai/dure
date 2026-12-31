import { useEffect, useRef, useState } from "react";
import type { Provider } from "@/types";
import type { StartNewAgentRequest } from "@/lib/work/newAgentDraft";
import { autoPermission } from "@/lib/work/newAgentProvider";
import { NewAgentNotStarted, type StartNewAgent } from "@/lib/work/startNewAgent";
import type { useWorkNew } from "./useWorkNew";

export type PickDuringCheck = (provider: Provider, accountId?: string | null) => void;

export type ProviderPick = { provider: Provider; accountId?: string | null };

export function pickedRequest(
	request: StartNewAgentRequest, { provider, accountId }: ProviderPick,
	selected: ReturnType<typeof useWorkNew>["selectedAccount"],
): StartNewAgentRequest {
	return {
		...request, requestId: crypto.randomUUID(), provider, autoProvider: false, placeChosen: true,
		workLevel: undefined, workLevelRoute: undefined, effort: null,
		accountId: accountId === undefined ? selected(provider, request.hostId) : accountId,
		accountChoice: accountId === undefined ? "app_selected" : "fixed",
		permission: autoPermission(request.permission),
	};
}

/** A manual pick can replace a waiting preparation only after it has
 * confirmed that no start happened and released the draft. */
export function useWorkProviderCheck(state: ReturnType<typeof useWorkNew>, launch: StartNewAgent) {
	const [pick, setPick] = useState<PickDuringCheck>();
	const current = useRef<AbortController | undefined>(undefined);
	useEffect(() => () => {
		current.current?.abort();
		current.current = undefined;
	}, []);
	async function send(request: StartNewAgentRequest, onManual: (request: StartNewAgentRequest) => void) {
		if (!request.autoProvider || request.checkOnly) return launch(request);
		const controller = new AbortController();
		current.current = controller;
		const { signal } = controller;
		let manual: StartNewAgentRequest | undefined;
		const select: PickDuringCheck = (provider, accountId) => {
			if (signal.aborted || current.current !== controller) return;
			manual = pickedRequest(request, { provider, accountId }, state.selectedAccount);
			controller.abort();
		};
		try {
			return await launch(request, {
				signal,
				checking(active) {
					if (current.current !== controller) return;
					setPick(active ? () => select : undefined);
				},
			});
		} catch (error) {
			if (!manual || current.current !== controller || !state.open ||
				!(error instanceof NewAgentNotStarted)) throw error;
			// A definite refusal may have arrived while the person was
			// picking. Unlock also recovers files omitted from storage.
			if (error.draft) manual = { ...manual, files: error.draft.files };
			onManual(manual);
			state.restoreAttempt(manual, true);
			return launch(manual);
		} finally {
			current.current = undefined;
			setPick(undefined);
		}
	}
	return { pick, send };
}
