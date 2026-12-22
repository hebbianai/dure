/**
 * Answering a phone that asked to stop and remove one of this desktop's
 * agents. The decision is [`answerHubAgentRemove`]'s; this hook only listens.
 *
 * # Only the main window
 *
 * Every window hears the event, and a removal *writes*. Answering only in the
 * main window keeps one removal per press.
 */

import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { answerHubAgentRemove } from "@/lib/hub/agentRemoveBridge";
import type { HubAgentRemoveDispatch } from "@/lib/hub/agentRemoveWire";
import { hubAgentRemoveResult } from "@/lib/ipc/system";
import { isMainWindow } from "@/lib/workspace/window/windows";

export function useHubAgentRemove(): void {
	useEffect(() => {
		if (!isMainWindow()) return;
		let disposed = false;
		const pending = listen<HubAgentRemoveDispatch>(
			"hub://agent-remove",
			(event) => {
				void answerHubAgentRemove(event.payload, hubAgentRemoveResult);
			},
		);
		void pending.then((unlisten) => {
			if (disposed) unlisten();
		});
		return () => {
			disposed = true;
			void pending.then((unlisten) => unlisten());
		};
	}, []);
}
