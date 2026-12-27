import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useRef } from "react";
import { t } from "@/lib/i18n";
import { settleDurableAppState } from "@/lib/persistence/durableAppStateSettlement";
import { checkpointWindowWork } from "@/lib/persistence/windowWorkCheckpoint";
import { disposableListener } from "@/lib/platform/disposableListener";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import { showErrorToast } from "@/lib/toast";
import { createDurableWindowCloseBarrier } from "@/lib/workspace/window/durableWindowClose";

/** What the native app tells its windows before it asks them to close for a
 *  quit (src-tauri/src/durable_window_exit.rs). */
const APP_QUITTING_EVENT = "dure://app/quitting";

export interface DurableWindowCloseOptions {
	readonly enabled?: boolean;
	readonly prepare?: () => Promise<void> | void;
	/** Asked once the preparation is done: whether the window stays open. It
	 *  is not asked while the app is quitting. */
	readonly stays?: () => boolean;
	readonly close?: () => Promise<void>;
	readonly onFailure?: (error: unknown) => Promise<void> | void;
}

/** Installs the single close transaction for a state-owning WebView. */
export function useDurableWindowClose(
	options: DurableWindowCloseOptions = {},
): void {
	const runtimeRef = useRef(options);
	runtimeRef.current = options;

	useEffect(() => {
		if (options.enabled === false) return;
		const win = getCurrentWindow();
		const barrier = createDurableWindowCloseBarrier({
			prepare: () => runtimeRef.current.prepare?.(),
			stays: () => runtimeRef.current.stays?.() ?? false,
			settleDurableState: async () => {
				const resume = await checkpointWindowWork();
				try { await settleDurableAppState(); } finally { resume(); }
			},
			close: () => runtimeRef.current.close?.() ?? win.close(),
			onFailure: async (error) => {
				showErrorToast(t("persistence.windowClose.failedCloseAgain"));
				await runtimeRef.current.onFailure?.(error);
			},
		});
		const unlisten = win.onCloseRequested((event) => barrier.handle(event));
		const stopHearingQuit = disposableListener(
			listenWhenReady(APP_QUITTING_EVENT, () => barrier.appQuitting()),
		);
		return () => {
			stopHearingQuit();
			void unlisten.then((dispose) => dispose());
		};
	}, [options.enabled]);
}
