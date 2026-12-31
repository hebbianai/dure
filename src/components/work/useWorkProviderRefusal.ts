import { PROVIDER_CHECKING } from "../../../cli/lib/contracts/launch-provider.mjs";
import { dureBackendRefused } from "@/lib/ipc/dureBackend";
import { useEffect } from "react";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { workLevelPins } from "@/lib/work/newAgentDraft";
import { refusedProviderChoice } from "@/lib/work/providerRefusal";
import type { useWorkNew } from "./useWorkNew";

/** A start's refusal describes that exact target and permission choice.
 * Changing either or finishing local setup invalidates it. */
export function useWorkProviderRefusal(
	state: ReturnType<typeof useWorkNew>,
	failed: unknown,
	failedFor: Pick<typeof state.choices, "hostId" | "projectId" | "permission" | "interactionPreference" | "workLevel" | "effort"> | undefined,
	setCause: (cause: undefined) => void,
	setError: (error: undefined) => void,
) {
	const refusedStart = refusedProviderChoice(failed);
	const unfinished = dureBackendRefused(failed, PROVIDER_CHECKING);
	const sameStart = state.choices.autoProvider && failedFor?.hostId === state.choices.hostId &&
		failedFor.projectId === state.choices.projectId && failedFor.permission === state.choices.permission &&
		failedFor.interactionPreference === state.choices.interactionPreference &&
		JSON.stringify(workLevelPins(failedFor.workLevel)) === JSON.stringify(workLevelPins(state.choices.workLevel)) &&
		(!failedFor.workLevel || failedFor.effort === state.choices.effort);
	const refusal = state.choices.autoProvider && !state.attempt && !unfinished
		? (sameStart && refusedStart ? refusedStart : refusedProviderChoice(state.auto?.error)) : undefined;
	useEffect(() => {
		if ((refusedStart || unfinished) && !sameStart && !state.auto?.pending) {
			setCause(undefined);
			setError(undefined);
		}
	}, [failed, sameStart, state.auto?.pending, setCause, setError]);
	const localSetup = refusal && !state.choices.hostId && state.profile === LOCAL_BACKEND_PROFILE &&
		state.installed.includes("antigravity") ? {
			accounts: state.accounts,
			onClosed: () => {
				setCause(undefined);
				setError(undefined);
				state.auto.refreshPreview();
			},
		} : undefined;
	return { refusal, refusedStart, localSetup, unfinished: unfinished && sameStart };
}
