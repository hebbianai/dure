// Settings › Shortcuts › Quick message (#3098): records the key that opens the
// quick message box from any app, clears it, and says so when the native side
// can't hold it or when it also runs one of the app's own shortcuts.
import { X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { FlatRow } from "@/components/settings/FlatRow";
import { ShortcutConflictBadge } from "@/components/settings/ShortcutConflictBadge";
import { useQuickMessageShortcutSetting } from "@/components/settings/useQuickMessageShortcutSetting";
import { IconButton } from "@/components/ui/icon-button";
import { ShortcutKeys } from "@/components/ui/kbd";
import { Titled } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import type { QuickMessageShortcutAnswer } from "@/lib/ipc/quickMessage";
import { readSystemShortcut, systemModifierCaps, systemShortcutCaps } from "@/lib/quickMessage/systemShortcut";
import { setShortcutCaptureActive } from "@/lib/settings/shortcutBindings";
import { cn } from "@/lib/utils";

/** The line under the row for the native side's answer about the saved key,
 * if it needs one. */
function answerLine(state: QuickMessageShortcutAnswer | null): { text: string; failed: boolean } | null {
	switch (state) {
		case "taken":
			return { text: t("settings.shortcuts.quickMessage.taken"), failed: true };
		case "unsupported":
			// Nothing the person did, and nothing to fix here.
			return { text: t("settings.shortcuts.quickMessage.unsupported"), failed: false };
		case "invalid":
			return { text: t("settings.shortcuts.quickMessage.notHeld"), failed: true };
		default:
			return null;
	}
}

/** Why the last key pressed while recording was not taken. */
type RecordingHint = "modifier" | "notHeld" | null;

export function QuickMessageShortcutSetting({ onRecordStart }: { onRecordStart?: () => void }) {
	const { accelerator, state, conflict, platform, choose } = useQuickMessageShortcutSetting();
	const [recording, setRecording] = useState(false);
	const [hint, setHint] = useState<RecordingHint>(null);
	const recorder = useRef<HTMLButtonElement>(null);

	useEffect(() => {
		if (!recording) return;
		// The app's own shortcuts stand down while a key is recorded, or the
		// key pressed would run one of them too.
		setShortcutCaptureActive(true);
		const stop = () => setRecording(false);
		const onKey = (event: KeyboardEvent) => {
			event.preventDefault();
			event.stopPropagation();
			const press = readSystemShortcut(event, platform);
			if (press.kind === "cancel") stop();
			else if (press.kind === "needsModifier") setHint("modifier");
			else if (press.kind === "unsupported") setHint("notHeld");
			else if (press.kind === "shortcut") {
				stop();
				choose(press.accelerator);
			}
		};
		// A press anywhere else, or the window going to the back, ends it.
		const onPointer = (event: PointerEvent) => {
			if (!(event.target instanceof Node && recorder.current?.contains(event.target))) stop();
		};
		window.addEventListener("keydown", onKey, true);
		window.addEventListener("pointerdown", onPointer, true);
		window.addEventListener("blur", stop);
		return () => {
			window.removeEventListener("keydown", onKey, true);
			window.removeEventListener("pointerdown", onPointer, true);
			window.removeEventListener("blur", stop);
			setShortcutCaptureActive(false);
		};
	}, [recording, platform, choose]);

	const caps = accelerator === null ? null : systemShortcutCaps(accelerator, platform);
	const line = answerLine(state);
	const modifiers = systemModifierCaps(platform);
	const recordingText =
		hint === "modifier"
			? t("settings.shortcuts.quickMessage.includeModifier", {
					control: modifiers.Control,
					alt: modifiers.Alt,
					command: modifiers.Super,
				})
			: hint === "notHeld"
				? t("settings.shortcuts.quickMessage.notHeld")
				: t("settings.shortcuts.capture.pressKey");

	return (
		<section className="flex w-full flex-col gap-2 border-t border-border py-6">
			<FlatRow
				title={t("app.quickMessage.title")}
				badge={conflict ? <ShortcutConflictBadge /> : undefined}
				desc={t("settings.shortcuts.quickMessage.desc")}
			>
				<span className="flex items-center gap-1">
					<Titled title={t("settings.shortcuts.capture.hint")}>
						<button
							ref={recorder}
							type="button"
							onClick={() => {
								setHint(null);
								setRecording(true);
								onRecordStart?.();
							}}
							className="flex shrink-0 items-center gap-1 rounded px-1 py-0.5 hover:bg-accent"
						>
							{recording ? (
								// Long words wrap here rather than push the row's title aside.
								<span className="max-w-56 text-left text-[11px] text-status-run">{recordingText}</span>
							) : caps ? (
								<ShortcutKeys keys={[caps]} />
							) : (
								<span className="text-[11px] text-muted-foreground">
									{t("settings.shortcuts.quickMessage.notSet")}
								</span>
							)}
						</button>
					</Titled>
					{accelerator !== null && (
						<IconButton
							onClick={() => choose(null)}
							title={t("settings.shortcuts.unassign")}
							className="hover:text-destructive"
						>
							<X />
						</IconButton>
					)}
				</span>
			</FlatRow>
			<div aria-live="polite">
				{line && (
					<p className={cn("text-xs", line.failed ? "text-status-warn" : "text-muted-foreground")}>{line.text}</p>
				)}
			</div>
		</section>
	);
}
