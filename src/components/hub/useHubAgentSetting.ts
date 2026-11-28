/**
 * Answering a phone that changed a setting of one of this desktop's agents,
 * such as muting its notifications. The decision is
 * [`answerHubAgentSetting`]'s; this hook only listens.
 *
 * # Only the main window
 *
 * Every window hears the event, and a setting *writes*. One window answering
 * keeps one write per press, the rule `useHubSessionAccount` follows.
 */

import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { answerHubAgentSetting } from "@/lib/hub/agentSettingBridge";
import type { HubAgentSettingDispatch } from "@/lib/hub/agentSettingWire";
import { hubAgentSettingResult } from "@/lib/ipc/system";
import { isMainWindow } from "@/lib/workspace/window/windows";

export function useHubAgentSetting(): void {
	useEffect(() => {
		if (!isMainWindow()) return;
		let disposed = false;
		const pending = listen<HubAgentSettingDispatch>(
			"hub://agent-setting",
			(event) => {
				void answerHubAgentSetting(event.payload, hubAgentSettingResult);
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
