import { lazy, Suspense, useCallback, useEffect, useRef } from "react";
import { LazyOverlayFallback } from "@/components/common/LazyOverlayFallback";
import type { FeedbackCaptureResult } from "@/components/feedback/FeedbackDialog";
import { onFeedbackRequest } from "@/lib/feedback/feedbackActivation";
import { feedbackCaptureMainWindow } from "@/lib/ipc/feedback";
import { errorMessage } from "@/lib/payloadGuards";
import { useCatalogShortcuts } from "@/lib/settings/catalogShortcuts";
import { useOverlayActivation } from "@/lib/ui/overlayActivation";

/** How long the launcher waits for `feedback_capture_main_window` before
 *  opening the dialog without a screenshot.
 *
 *  Not a retry or a smoothing timer over a flaky call: it is the bound on a
 *  single OS call that has no bound of its own. `busyRef` below is released
 *  only when the dialog closes, and the dialog only opens once the capture
 *  settles — so a capture that never settles took out both entry points for
 *  the rest of the session, silently. The user pressed a key; they get the
 *  dialog, screenshot or not. */
const CAPTURE_DEADLINE_MS = 10_000;

/** The capture's own rejection code when it ran past `CAPTURE_DEADLINE_MS`.
 *  Shaped like feedback_capture.rs's other codes so the dialog's existing
 *  generic branch reports it the same way. */
const CAPTURE_TIMEOUT_REASON = "capture_timed_out";

const FeedbackDialog = lazy(() =>
	import("@/components/feedback/FeedbackDialog").then((module) => ({
		default: module.FeedbackDialog,
	})),
);

/** Keep the feedback dialog's form, preview and submit code out of cold
 * startup, mirroring LazyQuickDispatchOverlay/LazyNativeSearchDialog. This
 * tiny launcher owns every activation path — the ⌘⇧/ chord and the search
 * dialog's "Send feedback" command — so it can await the window capture
 * BEFORE the dialog chunk ever mounts. The dialog covers the whole window;
 * capturing after it opens would photograph the feedback form itself
 * instead of the app underneath it. Nothing renders here until the capture
 * (success or failure) has already resolved. */
export function LazyFeedbackDialog() {
	const { activation, open, close } = useOverlayActivation<{
		capture: FeedbackCaptureResult;
	}>();
	// True from the moment a capture starts until the dialog closes — guards
	// against a second ⌘⇧/ press re-capturing (photographing the open
	// feedback form) or opening again and remounting the dialog, which
	// would discard whatever the user had already typed (review finding).
	const busyRef = useRef(false);

	const activate = useCallback(async () => {
		if (busyRef.current) return;
		busyRef.current = true;
		let deadline: ReturnType<typeof setTimeout> | undefined;
		let capture: FeedbackCaptureResult;
		try {
			const screenshot = await Promise.race([
				feedbackCaptureMainWindow(),
				new Promise<never>((_resolve, reject) => {
					deadline = setTimeout(
						() => reject(new Error(CAPTURE_TIMEOUT_REASON)),
						CAPTURE_DEADLINE_MS,
					);
				}),
			]);
			capture = { ok: true, screenshot };
		} catch (error) {
			capture = { ok: false, reason: errorMessage(error) };
		} finally {
			clearTimeout(deadline);
		}
		open({ capture });
	}, [open]);

	// requestFeedback() itself is only dispatched once its caller's own UI is
	// already gone (NativeSearchDialog fires it from Radix's
	// onCloseAutoFocus, its real close-completion signal — see that file),
	// so this listener needs no delay of its own: by the time the bus event
	// arrives, whatever was on screen before is already off it.
	useEffect(() => onFeedbackRequest(() => void activate()), [activate]);
	useCatalogShortcuts("capture", [
		{
			id: "send-feedback",
			yieldTo: ["terminal-first"],
			run: () => {
				void activate();
			},
		},
	]);

	const dismiss = useCallback(() => {
		busyRef.current = false;
		close();
	}, [close]);

	if (!activation) return null;
	return (
		<Suspense fallback={<LazyOverlayFallback />}>
			<FeedbackDialog
				key={activation.revision}
				open
				onOpenChange={(isOpen) => {
					if (!isOpen) dismiss();
				}}
				capture={activation.capture}
			/>
		</Suspense>
	);
}
