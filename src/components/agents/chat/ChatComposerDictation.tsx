import { Mic, Square } from "lucide-react";
import { useEffect, useRef } from "react";
import type { Dictation } from "@/components/agents/chat/useDictation";
import { useHeldFor } from "@/components/agents/chat/useHeldFor";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { IconButton } from "@/components/ui/icon-button";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { dictationModelMeta } from "@/lib/dictation/dictationModels";
import { downloadPercent, modelSize } from "@/lib/dictation/dictationText";
import { t } from "@/lib/i18n";
import { useShortcutKeys } from "@/lib/settings/catalogShortcuts";
import { formatShortcutTooltip } from "@/lib/settings/shortcutBindings";
import { cn } from "@/lib/utils";
import { isMacPlatform } from "@/lib/workspace/desktop/desktopPlatform";

/** Capture keeps the release coming to this button even outside the window.
 * Its target is then always the button, so hit-test the actual pointer. */
function watchPress(button: HTMLButtonElement, id: number, resolve: (inside: boolean) => void) {
	const doc = button.ownerDocument;
	const controller = new AbortController();
	const options = { signal: controller.signal };
	const end = (inside: boolean) => {
		controller.abort();
		resolve(inside);
	};
	const cancel = () => end(false);
	const check = (event: PointerEvent) => {
		if (event.pointerId !== id) return;
		if (event.type === "pointercancel" || event.type === "lostpointercapture") cancel();
		else if (!button.contains(doc.elementFromPoint(event.clientX, event.clientY))) cancel();
		else if (event.type === "pointerup") end(event.button === 0);
	};
	for (const type of ["pointermove", "pointerup", "pointercancel", "lostpointercapture"] as const) {
		button.addEventListener(type, check, options);
	}
	doc.defaultView?.addEventListener("blur", cancel, options);
	doc.addEventListener("visibilitychange", cancel, options);
	return cancel;
}

/** The composer's microphone: press to dictate, press again to put what was
 * said into the draft. While it listens it wears a ring as wide as the voice
 * is loud, so a microphone that hears nothing shows before the words are
 * lost. */
export function ChatComposerDictationButton({ dictation }: { dictation: Dictation }) {
	const keys = useShortcutKeys("toggle-dictation");
	const cancelPress = useRef<() => void>(undefined);
	const clickAction = useRef<"start" | "stop" | "ignore">(undefined);
	useEffect(() => () => cancelPress.current?.(), []);
	if (!dictation.available) return null;
	const { open } = dictation;
	const listening = dictation.phase === "listening";
	const label = t(listening ? "agents.chat.dictation.stop" : open ? "common.cancel" : "agents.chat.dictation.start");
	const level = listening ? (dictation.status?.level ?? 0) : 0;
	return (
		<IconButton
			data-slot="chat-composer-dictation"
			title={formatShortcutTooltip(label, keys)}
			aria-label={label}
			pressed={open}
			disabled={!dictation.canToggle}
			onPointerDown={(event) => {
				const button = event.currentTarget;
				clickAction.current = "ignore";
				if (event.defaultPrevented || button.ownerDocument.hidden || (event.ctrlKey && isMacPlatform())) return;
				const { startOnPress } = dictation;
				if (!startOnPress || event.pointerType !== "mouse" || !event.isPrimary || event.button !== 0 ||
					event.altKey || event.shiftKey || event.ctrlKey || event.metaKey) {
					clickAction.current = open ? "stop" : "start";
					return;
				}
				button.setPointerCapture(event.pointerId);
				startOnPress(new Promise((resolve) => {
					cancelPress.current = watchPress(button, event.pointerId, resolve);
				}));
			}}
			// The cursor stays in the draft: Escape and Enter are for it, and the
			// words land there.
			onMouseDown={(event) => {
				event.preventDefault();
				event.currentTarget.form?.querySelector("textarea")?.focus();
			}}
			onClick={(event) => {
				// Never turn a stop into a new start if Escape got there first.
				// Keyboard and assistive clicks don't need a matching press.
				if (event.detail && clickAction.current && clickAction.current !== (open ? "stop" : "start")) return;
				dictation.toggle();
			}}
			className={cn("size-7 rounded-full", open && "text-foreground")}
			style={
				listening
					? { boxShadow: `0 0 0 ${1 + Math.round(level * 5)}px color-mix(in oklab, var(--foreground) 24%, transparent)` }
					: undefined
			}
		>
			{open ? <Square aria-hidden="true" /> : <Mic aria-hidden="true" />}
		</IconButton>
	);
}

/** What dictation is doing, in the composer's box above the draft: the
 * question before a model is fetched, then one quiet line for each step. */
export function ChatComposerDictationLine({ dictation }: { dictation: Dictation }) {
	const { phase, slow, status } = dictation;
	const reading = useHeldFor(phase === "reading", 1_000);
	if (phase === "idle" || (phase === "reading" && !reading && !slow)) return null;
	if (phase === "asking") {
		return (
			<InlineConfirmRow
				wholeQuestion
				question={t("agents.chat.dictation.downloadQuestion", { size: modelSize(status?.modelBytes ?? 0) })}
				confirmLabel={t("agents.chat.dictation.download")}
				confirmVariant="default"
				onConfirm={dictation.download}
				onCancel={dictation.cancel}
			/>
		);
	}
	const line =
		phase === "downloading"
			? t("agents.chat.dictation.downloading", { percent: status ? downloadPercent(status) : 0 })
			: phase === "listening"
				? t("agents.chat.dictation.listening")
				: phase === "opening"
					? t("agents.chat.dictation.opening")
					: t(slow ? "agents.chat.dictation.readingSlowly" : "agents.chat.dictation.reading");
	const message = (
		<TextShimmer
			role="status"
			data-slot="chat-composer-dictation-line"
			active={phase !== "listening"}
			className="min-w-0 break-words px-1 text-[0.85em] text-muted-foreground"
		>
			{line}
		</TextShimmer>
	);
	const faster = status?.fasterModel;
	const selectedFaster = dictation.selectedFasterModel;
	if (phase !== "reading" || !slow || (!faster && !selectedFaster)) return message;
	const fasterName = faster ? dictationModelMeta(faster.id).name : "";
	return (
		<div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
			{message}
			{selectedFaster ? (
				<span role="status" className="px-1 text-xs text-muted-foreground">
					{t("agents.chat.dictation.fasterSelected", { model: selectedFaster })}
				</span>
			) : faster?.downloading ? (
				<span role="status" className="px-1 text-xs text-muted-foreground">
					{t("agents.chat.dictation.downloading", {
						percent: downloadPercent({ modelBytes: faster.bytes, receivedBytes: faster.receivedBytes ?? 0 }),
					})}
				</span>
			) : faster && dictation.chooseFasterModel && (
				<Button
					type="button"
					variant="outline"
					size="xs"
					wrap
					onMouseDown={(event) => event.preventDefault()}
					onClick={dictation.chooseFasterModel}
				>
					{faster.installed
						? t("agents.chat.dictation.useFaster", { model: fasterName })
						: t("agents.chat.dictation.downloadFaster", { model: fasterName, size: modelSize(faster.bytes) })}
				</Button>
			)}
			<ErrorText>{dictation.fasterError}</ErrorText>
		</div>
	);
}
