import { type Ref, useImperativeHandle, useLayoutEffect, useRef, useState } from "react";
import { useDictation } from "@/components/agents/chat/useDictation";
import { useShownToPerson } from "@/components/workspace/PaneShownContext";
import {
	speechRanges,
	discardDictation,
	draftText,
	editDictation,
	followDictation,
	typedDraft,
} from "@/lib/dictation/dictationDraft";
import type { DictationWords } from "@/lib/ipc/dictation";
import { noteUserInput } from "@/lib/scheduling/interactionSignals";

/** Until Stop, the caller's saved draft contains only the person's edits.
 * The field also shows the current recording, which Escape can still undo. */
export function useDictatedDraft({
	value, onValueChange, onDraftCaret, onSubmit, holdSubmit, locked, inputRef,
}: {
	value: string;
	onValueChange(value: string): void;
	onDraftCaret?(at: number, speechBefore: number): void;
	onSubmit(): void;
	holdSubmit?(): ((ok: boolean) => void) | undefined;
	locked: boolean;
	inputRef?: Ref<HTMLTextAreaElement>;
}) {
	const field = useRef<HTMLTextAreaElement>(null);
	useImperativeHandle(inputRef, () => field.current!, []);
	const [speech, setSpeech] = useState<ReturnType<typeof speechRanges>>();
	const draft = speech && typedDraft(value, speech);
	if (speech && draft && speech.against !== value) setSpeech(speechRanges(draft));
	const [announcement, setAnnouncement] = useState<{ id: number; text: string }>();
	const [composing, setComposing] = useState(false);
	const [send, setSend] = useState<"requested" | { after: string }>();
	const held = useRef<((ok: boolean) => void) | undefined>(undefined);
	const replaced = useRef<{ start: number; end: number } | undefined>(undefined);
	useLayoutEffect(() => {
		const input = field.current!;
		const beforeEdit = () => {
			const { selectionStart: start, selectionEnd: end } = input;
			replaced.current = start === end ? undefined : { start, end };
		};
		input.addEventListener("beforeinput", beforeEdit);
		return () => {
			input.removeEventListener("beforeinput", beforeEdit);
			held.current?.(false);
		};
	}, []);
	const restore = useRef<{ start: number; end: number; text: string } | null>(null);
	const selection = () => ({
		start: field.current?.selectionStart ?? value.length,
		end: field.current?.selectionEnd ?? value.length,
	});
	const reportCaret = () => {
		if (!onDraftCaret) return;
		const current = selection();
		const at = draft ? discardDictation(draft, current).start : current.start;
		onDraftCaret(at, current.start - at);
	};
	const update = (words: DictationWords, final: boolean) => {
		const next = followDictation(draft ?? typedDraft(value), words, selection());
		const text = draftText(next.draft.parts);
		restore.current = { ...next.selection, text };
		if (next.added) setAnnouncement({ id: words.settled.length, text: next.added });
		if (!final) return setSpeech(speechRanges(next.draft));
		setSpeech(undefined);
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
		reportCaret();
		// Submit through the latest caller, after it has the final draft and
		// can apply its usual attachment, readiness and duplicate-send checks.
		if (send && send !== "requested") {
			setSend(undefined);
			const ok = send.after === value && !locked;
			if (held.current) held.current(ok);
			else if (ok) onSubmit();
			held.current = undefined;
			return;
		}
		if (dictation.phase === "idle") {
			if (draft) {
				restore.current = { ...discardDictation(draft, selection()), text: value };
				setSpeech(undefined);
			}
			if (send) {
				held.current?.(false);
				held.current = undefined;
				setSend(undefined);
			}
			return;
		}
		if (dictation.open && !draft && announcement) setAnnouncement(undefined);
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
		reportCaret,
		dictation,
		announcement,
		parts: draft?.parts,
		value: draft ? draftText(draft.parts) : value,
		setComposing,
		change(text: string, caret: number) {
			noteUserInput();
			const before = replaced.current;
			replaced.current = undefined;
			if (!draft) return onValueChange(text);
			const next = editDictation(draft, text, caret, before);
			const ranges = speechRanges(next);
			setSpeech(ranges);
			onValueChange(ranges.against);
		},
		submit() {
			if (send) return;
			if (!dictation.cancellable) return onSubmit();
			held.current = holdSubmit?.();
			setSend("requested");
		},
	};
}
