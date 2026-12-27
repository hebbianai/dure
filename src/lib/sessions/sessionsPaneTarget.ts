import { emitTo } from "@tauri-apps/api/event";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import { useWorkImportSessionStore } from "@/lib/work/workImportSessionStore";
import {
	isFullWindow,
	restoreWindowAfterSecondaryClose,
} from "@/lib/workspace/window/windows";
import type { Provider } from "@/types";

const SESSIONS_PANE_REVEAL_EVENT = "dure:sessions-pane-reveal";

export interface SessionsPaneTarget {
	readonly provider: Provider;
	readonly conversationId: string;
	readonly sessionId: string;
	readonly workspaceId: string;
	readonly nonce: number;
}

type SessionsRevealPayload = Omit<SessionsPaneTarget, "nonce"> & {
	readonly destination?: "work";
};

interface SessionsRevealTransport<Payload> {
	readonly isFullWindow: () => boolean;
	readonly emitToMain: (payload: Payload) => Promise<void>;
	readonly focusMain: () => Promise<void>;
}

/** Opens Work's past CLI session importer dialog pre-filtered to the held
 * `conversationId` (#4620). In a secondary window it hands the target to the
 * main window and brings it forward without starting or stopping any session. */
export async function openConversationInWorkImporter(
	target: Omit<SessionsPaneTarget, "nonce">,
	transport: SessionsRevealTransport<SessionsRevealPayload> = {
		isFullWindow,
		emitToMain: (payload) => emitTo("main", SESSIONS_PANE_REVEAL_EVENT, payload),
		focusMain: () => restoreWindowAfterSecondaryClose("main"),
	},
): Promise<void> {
	if (transport.isFullWindow()) {
		useWorkImportSessionStore
			.getState()
			.openDialog({ query: target.conversationId });
		return;
	}
	await transport.emitToMain({ ...target, destination: "work" }).catch(() => {});
	await transport.focusMain().catch(() => {});
}

/** Listens in the main window for secondary-window requests to open a
 * conversation in Work's past-session importer. */
export function installSessionsPaneRevealListener(): () => void {
	let disposed = false;
	let unlisten: (() => void) | undefined;
	void listenWhenReady<SessionsRevealPayload>(
		SESSIONS_PANE_REVEAL_EVENT,
		(event) => {
			if (disposed || !event.payload?.conversationId) return;
			useWorkImportSessionStore
				.getState()
				.openDialog({ query: event.payload.conversationId });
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
