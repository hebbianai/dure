import { useWorkConversationStore } from "./workConversationStore";
import { useWorkStartQueueStore } from "./workStartQueueStore";
import { signInDraft } from "./workNewSignIn";
import type { NewAgentChoices } from "./newAgentDraft";
export type { NewAgentChoices } from "./newAgentDraft";
import type { StartedNewAgent, StartNewAgentRequest } from "./newAgentDraft";
import { create } from "zustand";
import type { QuickDispatchPrefill } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import { agentKey } from "@/lib/work/conversationList";
import {
	NEW_AGENT_DRAFT,
	changeNewAgentChoices,
} from "@/lib/work/newAgentDraft";

interface WorkNewState {
	open: boolean;
	focusRequest: number;
	attempt: StartNewAgentRequest | null;
	started: StartedNewAgent | null;
	/** The start on its way waits for the person's answer about its folder. */
	folderWaits: boolean;
	/** True once the person explicitly picked a provider for this draft. */
	providerChosen: boolean;
	setStarted(started: StartedNewAgent): void;
	setAttempt(attempt: StartNewAgentRequest | null): void;
	restoreAttempt(attempt: StartNewAgentRequest, sending?: boolean): void;
	choices: NewAgentChoices | null;
	show(initial: NewAgentChoices, prefill?: QuickDispatchPrefill): void;
	change(patch: Partial<NewAgentChoices>): void;
	applyAutoProvider(provider: NewAgentChoices["provider"], accountId: string | null): void;
	close(): void;
}

/** The list's row of the conversation the person just started from New,
 * which stands first there; none before one was started. */
export function startedRowKey({ started }: Pick<WorkNewState, "started">): string | undefined {
	return started ? agentKey(started.profile, started.agentId) : undefined;
}

/** Window selection and launch choices only. Conversation drafts keep the note. */
export const useWorkNewStore = create<WorkNewState>((set, get) => ({
	open: false,
	focusRequest: 0,
	attempt: null,
	started: null,
	folderWaits: false,
	providerChosen: false,
	setStarted: (started) => set({ started }),
	setAttempt: (attempt) => set({ attempt }),
	restoreAttempt: (attempt, sending = false) => {
		const { body, files, requestId: _key, checkOnly: _read, manualLogin: _login, ...choices } = attempt;
		useComposerDrafts.getState().change(NEW_AGENT_DRAFT, () => ({ body, files, sending }));
		set({ attempt, choices });
	},
	choices: null,
	show: (initial, prefill) => {
		const drafts = useComposerDrafts.getState();
		const draft = draftAt(drafts, NEW_AGENT_DRAFT);
		const kept = Boolean(draft.body || draft.files.length || draft.sending);
		if (!kept && !prefill && !get().choices && !get().attempt) {
			const recovered = signInDraft();
			if (recovered) {
				drafts.change(NEW_AGENT_DRAFT, () => ({ body: recovered.body, files: recovered.files }));
				initial = recovered.choices;
			}
		}
		if (prefill && !kept)
			drafts.change(NEW_AGENT_DRAFT, () => ({ body: prefill.promptText }));
		useWorkConversationStore.getState().leaveAppRequests();
		useWorkStartQueueStore.getState().clearSelection();
		set((state) => ({
			open: true,
			focusRequest: state.focusRequest + 1,
			providerChosen: kept && state.choices ? state.providerChosen : false,
			choices:
				kept && state.choices
					? state.choices
					: {
							...initial,
							...(prefill
								? {
										projectId: prefill.projectId,
										name: prefill.typedName || null,
									}
								: {}),
						},
		}));
	},
	change: (patch) =>
		set((state) => ({
			providerChosen:
				patch.provider !== undefined ? true : state.providerChosen,
			choices: state.choices && changeNewAgentChoices(state.choices, patch),
		})),
	applyAutoProvider: (provider, accountId) =>
		set((state) => ({
			choices:
				state.choices &&
				changeNewAgentChoices(state.choices, {
					provider,
					accountId,
					model: null,
					effort: null,
					permission: "inherit",
				}),
		})),
	close: () => set({ open: false }),
}));
