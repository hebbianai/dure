import { useLayoutEffect, useRef } from "react";
import {
	type QuickDispatchIntentV1,
	waitingForServerSignIn,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";
import { useQuickDispatchIntents } from "@/lib/agents/quickDispatch/useQuickDispatchIntents";
import { type ComposerDraft, useComposerDrafts } from "@/lib/team/composerDrafts";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";
import { startWorkNewTerminal } from "@/lib/work/startWorkNewTerminal";
import { sameTerminalDestination, showsSignInMessage } from "@/lib/work/workNewSignIn";
import type { useWorkNew } from "./useWorkNew";

export function useWorkNewTerminal(
	state: ReturnType<typeof useWorkNew>,
	draft: ComposerDraft,
	adding: boolean,
	pickFolder: () => void,
	report: (message?: string) => void,
) {
	const { intents } = useQuickDispatchIntents();
	const matching = intents.filter((intent) => sameTerminalDestination(intent, state.choices, state.isRepo));
	const waiting = matching.reverse().find(waitingForServerSignIn);
	// Close removes a failure directly and keeps the text. A different window
	// sending it goes through pending first. Retire only our untouched copy.
	const displayed = useRef<{ entry: QuickDispatchIntentV1; claimed: boolean } | null>(null);
	useLayoutEffect(() => {
		if (waiting) {
			displayed.current = { entry: waiting, claimed: false };
			return;
		}
		const previous = displayed.current;
		if (!previous) return;
		const { entry } = previous;
		if (matching.some((one) => one.intentId === entry.intentId && one.state === "pending")) {
			previous.claimed = true;
			return;
		}
		displayed.current = null;
		if (
			previous.claimed &&
			!draft.sending &&
			sameTerminalDestination(entry, state.choices, state.isRepo) &&
			showsSignInMessage(entry, draft)
		) {
			useComposerDrafts.getState().change(NEW_AGENT_DRAFT, () => ({ body: "", files: [] }));
		}
	}, [intents, state.choices, state.isRepo, draft]);
	const disabled =
		draft.sending ||
		Boolean(state.attempt) ||
		adding ||
		(!draft.body.trim() && !draft.files.length) ||
		matching.some((intent) => intent.state === "pending");
	const start = () => {
		if (!disabled) void startWorkNewTerminal(state.isRepo, pickFolder, report, waiting);
	};
	return { intents, waiting, disabled, start };
}
