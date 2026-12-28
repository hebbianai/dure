import { type Ref, useImperativeHandle, useLayoutEffect, useRef, useState } from "react";
import { useDictation } from "@/components/agents/chat/useDictation";
import { useShownToPerson } from "@/components/workspace/PaneShownContext";
import {
	type DictationDraft,
	discardDictation,
	draftText,
	editDictation,
	followDictation,
	typedDraft,
	typedText,
} from "@/lib/dictation/dictationDraft";
import type { DictationWords } from "@/lib/ipc/dictation";
import { noteUserInput } from "@/lib/scheduling/interactionSignals";

/** Until Stop, the caller's saved draft contains only the person's edits.
 * The field also shows the current recording, which Escape can still undo. */
export function useDictatedDraft({
	value, onValueChange, onSubmit, locked, inputRef,
}: {
	value: string;
	onValueChange(value: string): void;
	onSubmit(): void;
	locked: boolean;
	inputRef?: Ref<HTMLTextAreaElement>;
}) {
	const field = useRef<HTMLTextAreaElement>(null);
	useImperativeHandle(inputRef, () => field.current!, []);
	const [draft, setDraft] = useState<DictationDraft>();
	const [announcement, setAnnouncement] = useState("");
	const [composing, setComposing] = useState(false);
	const [send, setSend] = useState<"requested" | { after: string }>();
	const restore = useRef<{ start: number; end: number; text: string } | null>(null);
	const selection = () => ({
		start: field.current?.selectionStart ?? value.length,
		end: field.current?.selectionEnd ?? value.length,
	});
	const update = (words: DictationWords, final: boolean) => {
		const next = followDictation(draft ?? typedDraft(value), words, selection());
		const text = draftText(next.draft.parts);
		restore.current = { ...next.selection, text };
		if (next.added) setAnnouncement(next.added);
		if (!final) return setDraft(next.draft);
		setDraft(undefined);
		noteUserInput();
		onValueChange(text);
		if (send === "requested") setSend({ after: text });
	};
	const dictation = useDictation({
		onScreen: useShownToPerson(),
		locked: locked || composing,
		onText: (text) => update({ settled: text.trim(), provisional: "" }, true),
	});
	useLayoutEffect(() => {
		const range = restore.current;
		if (range && range.text === field.current?.value) {
			field.current?.setSelectionRange(range.start, range.end);
			restore.current = null;
		}
		// Submit through the latest caller, after it has the final draft and
		// can apply its usual attachment, readiness and duplicate-send checks.
		if (send && send !== "requested") {
			setSend(undefined);
			if (send.after === value && !locked) onSubmit();
			return;
		}
		if (dictation.phase === "idle") {
			if (draft) {
				restore.current = { ...discardDictation(draft, selection()), text: value };
				setDraft(undefined);
			}
			if (send) setSend(undefined);
			return;
		}
		if (dictation.phase === "opening") setAnnouncement("");
		if (dictation.phase !== "listening") return;
		if (send) return dictation.toggle();
		const words = dictation.status?.words;
		if (!words || composing || locked) return;
		if (words.settled !== (draft?.settled ?? "") || words.provisional !== (draft?.provisional ?? "")) {
			update(words, false);
		}
	});

	return {
		field,
		dictation,
		announcement,
		parts: draft?.parts,
		value: draft ? draftText(draft.parts) : value,
		setComposing,
		change(text: string, caret: number) {
			noteUserInput();
			if (!draft) return onValueChange(text);
			const next = editDictation(draft, text, caret);
			setDraft(next);
			onValueChange(typedText(next.parts));
		},
		submit() {
			if (dictation.cancellable) setSend("requested");
			else if (!send) onSubmit();
		},
	};
}
