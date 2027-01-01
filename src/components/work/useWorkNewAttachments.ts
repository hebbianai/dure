import { useEffect, useRef, useState } from "react";
import { BACKEND_WAIT_MS } from "@/lib/ipc/dureBackend";
import { usePromptAttachments } from "@/components/agents/usePromptAttachments";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import type { TeamDraftFile } from "@/lib/team/teamModel";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";
import type { manualLogin } from "@/lib/work/providerRefusal";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import type { ProviderPick } from "./useWorkProviderCheck";

export type ManualLogin = NonNullable<ReturnType<typeof manualLogin>>;

/** A deferred Send belongs to the same draft choices, and a manual
 * account button also belongs to the refusal that offered it. */
export function useWorkNewAttachments({
	files, submitTarget, refusedBy, submit, onError, profile, retryProfile,
}: {
	files: readonly TeamDraftFile[];
	submitTarget: string;
	refusedBy: unknown;
	submit: (manual?: ManualLogin, picked?: ProviderPick) => void;
	retryProfile?: () => void;
	profile?: "checking" | "ready" | "older";
	onError: (message: string) => void;
}) {
	const deferred = useRef<{
		choices: ReturnType<typeof useWorkNewStore.getState>["choices"];
		manual?: ManualLogin;
		picked?: ProviderPick;
		profile?: { finish(ok: boolean): void; target: string };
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
			if (held.picked) submit(undefined, held.picked);
			else submit(held.manual);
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
	// A cold profile is one more input to the same Send as a file or
	// dictation. A failed file or a changed target cancels all of them.
	const [waiting, setWaiting] = useState(false);
	const [stopped, setStopped] = useState<{
		choices: ReturnType<typeof useWorkNewStore.getState>["choices"];
		older: boolean;
	}>();
	function release(ok: boolean, picked?: ProviderPick) {
		const held = deferred.current;
		if (!held?.profile) return;
		const { finish } = held.profile;
		held.profile = undefined;
		held.picked = picked;
		setWaiting(false);
		finish(ok);
	}
	useEffect(() => {
		const active = deferred.current?.profile;
		if (!active) return;
		const { open, choices } = useWorkNewStore.getState();
		if (!open || deferred.current?.choices !== choices) return release(false);
		if (profile === "older" || !profile) setStopped({ choices, older: profile === "older" });
		if (profile !== "checking" || !attachments.submitHeld() || active.target !== submitTarget)
			release(profile === "ready" && active.target === submitTarget);
	});
	// Never leave a Send armed indefinitely if the profile never arrives.
	useEffect(() => {
		if (!waiting) return;
		const deadline = setTimeout(() => {
			const held = deferred.current;
			if (!held?.profile) return;
			setStopped({ choices: held.choices, older: false });
			release(false);
		}, BACKEND_WAIT_MS);
		return () => clearTimeout(deadline);
	}, [waiting]);
	const interrupted = stopped?.choices === useWorkNewStore.getState().choices ? stopped : undefined;
	return {
		...attachments,
		waitingForProfile: waiting,
		older: interrupted?.older,
		timedOut: interrupted?.older === false,
		cancelProfile: () => release(false),
		pickProvider: (picked: ProviderPick) => release(true, picked),
		// Dictation holds a normal Send before the last words arrive.
		holdSubmit() {
			if (deferred.current?.profile) return;
			const finish = attachments.holdSubmit();
			if (finish) remember();
			return finish;
		},
		deferSubmit(manual?: ManualLogin) {
			if (deferred.current?.profile) return true;
			setStopped(undefined);
			if (!manual && (profile === "checking" || retryProfile)) {
				const finish = attachments.holdSubmit();
				if (finish) {
					deferred.current = { choices: useWorkNewStore.getState().choices, refusedBy, profile: { finish, target: submitTarget } };
					setWaiting(true);
					retryProfile?.();
				}
				return true;
			}
			if (!attachments.deferSubmit()) return false;
			remember(manual);
			return true;
		},
	};
}
