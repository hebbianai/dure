import { useRef } from "react";
import { usePromptAttachments } from "@/components/agents/usePromptAttachments";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import type { TeamDraftFile } from "@/lib/team/teamModel";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";
import type { manualLogin } from "@/lib/work/providerRefusal";
import { useWorkNewStore } from "@/lib/work/workNewStore";

export type ManualLogin = NonNullable<ReturnType<typeof manualLogin>>;

/** A deferred Send belongs to the same draft choices, and a manual
 * account button also belongs to the refusal that offered it. */
export function useWorkNewAttachments({
	files, submitTarget, refusedBy, submit, onError,
}: {
	files: readonly TeamDraftFile[];
	submitTarget: string;
	refusedBy: unknown;
	submit: (manual?: ManualLogin) => void;
	onError: (message: string) => void;
}) {
	const deferred = useRef<{
		choices: ReturnType<typeof useWorkNewStore.getState>["choices"];
		manual?: ManualLogin;
		refusedBy: unknown;
	} | undefined>(undefined);
	const attachments = usePromptAttachments<TeamDraftFile>({
		attachments: [...files],
		setAttachments: (next) =>
			useComposerDrafts.getState().change(NEW_AGENT_DRAFT, ({ files }) => ({
				files: typeof next === "function" ? next([...files]) : next,
			})),
		scope: NEW_AGENT_DRAFT,
		submitTarget,
		onError,
		onReadyToSubmit: () => {
			const held = deferred.current;
			deferred.current = undefined;
			if (!held || held.choices !== useWorkNewStore.getState().choices) return;
			if (held.manual && held.refusedBy !== refusedBy) return;
			submit(held.manual);
		},
		keep: (payload, file) => ({
			...payload,
			mediaType: file.type,
			bytes: file.size,
		}),
	});
	function remember(manual?: ManualLogin) {
		deferred.current = { choices: useWorkNewStore.getState().choices, manual, refusedBy };
	}
	return {
		...attachments,
		// Dictation holds a normal Send before the last words arrive.
		holdSubmit() {
			const finish = attachments.holdSubmit();
			if (finish) remember();
			return finish;
		},
		deferSubmit(manual?: ManualLogin) {
			if (!attachments.deferSubmit()) return false;
			remember(manual);
			return true;
		},
	};
}
