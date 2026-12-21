import { emitTo } from "@tauri-apps/api/event";
import { create } from "zustand";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { restoreWindowAfterSecondaryClose } from "@/lib/workspace/window/windows";
import { isFullWindow } from "@/lib/workspace/window/windows";
import type { Provider } from "@/types";

export const SESSIONS_PANE_REVEAL_EVENT = "dure:sessions-pane-reveal";

export interface SessionsPaneTarget {
	readonly provider: Provider;
	readonly conversationId: string;
	readonly sessionId: string;
	readonly workspaceId: string;
	readonly nonce: number;
}

let nextNonce = 0;

export const useSessionsPaneTargetStore = create<{
	readonly target: SessionsPaneTarget | null;
	setTarget: (target: Omit<SessionsPaneTarget, "nonce">) => void;
	clearTarget: (nonce: number) => void;
}>((set) => ({
	target: null,
	setTarget: (target) => set({ target: { ...target, nonce: ++nextNonce } }),
	clearTarget: (nonce) =>
		set((state) => (state.target?.nonce === nonce ? { target: null } : {})),
}));

/** Opens the Sessions sidebar tab on the conversation held by `target`.
 * In a full window this focuses the sidebar directly; in a secondary window
 * (such as the large Agent window) it hands the target to the main window and
 * brings that window forward without starting or stopping any session. */
export async function openConversationInSessions(
	target: Omit<SessionsPaneTarget, "nonce">,
	transport: {
		readonly isFullWindow: () => boolean;
		readonly emitToMain: (payload: Omit<SessionsPaneTarget, "nonce">) => Promise<void>;
		readonly focusMain: () => Promise<void>;
	} = {
		isFullWindow,
		emitToMain: (payload) => emitTo("main", SESSIONS_PANE_REVEAL_EVENT, payload),
		focusMain: () => restoreWindowAfterSecondaryClose("main"),
	},
): Promise<void> {
	if (transport.isFullWindow()) {
		useSessionsPaneTargetStore.getState().setTarget(target);
		useWindowSidebarStore.getState().showTab("recovery");
		return;
	}
	await transport.emitToMain(target).catch(() => {});
	await transport.focusMain().catch(() => {});
}

/** Listens in the main window for secondary-window requests to open a
 * conversation in the Sessions pane. */
export function installSessionsPaneRevealListener(): () => void {
	let disposed = false;
	let unlisten: (() => void) | undefined;
	void listenWhenReady<Omit<SessionsPaneTarget, "nonce">>(
		SESSIONS_PANE_REVEAL_EVENT,
		(event) => {
			if (disposed || !event.payload?.conversationId) return;
			useSessionsPaneTargetStore.getState().setTarget(event.payload);
			useWindowSidebarStore.getState().showTab("recovery");
		},
	).then((stop) => {
		if (disposed) stop();
		else unlisten = stop;
	});
	return () => {
		disposed = true;
		unlisten?.();
	};
}
