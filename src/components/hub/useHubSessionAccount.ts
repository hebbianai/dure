/**
 * Answering a phone that asked about, or asked to change, a session's account.
 *
 * The decisions are [`createHubSessionAccountAnswerer`]'s; this hook supplies
 * the parts that need a running window — the store, the shared usage
 * snapshot, the backends' account records, and the account selector's own
 * transition.
 *
 * # Only the main window
 *
 * Every window hears the event, and a switch *writes*: two windows answering
 * would be two restarts from one press. The same rule `useHubStartAgent`
 * follows for the same reason.
 *
 * # The source pane
 *
 * The selector passes the pane it sits in. A phone has no pane, so this hook
 * passes the pane that presents the agent when one exists, and otherwise the
 * agent's canonical pane id, which the transition treats as an unmounted
 * presentation — the agent and source fences still bind the switch.
 */

import { listen } from "@tauri-apps/api/event";
import { useEffect } from "react";
import { agentCredentialPort } from "@/lib/agents/agentCredentialPort";
import { createHubSessionAccountAnswerer } from "@/lib/hub/sessionAccountBridge";
import { sessionAccountReadPorts } from "@/lib/hub/sessionAccountReadPorts";
import type { HubSessionAccountDispatch } from "@/lib/hub/sessionAccountWire";
import { runWithManualMoveOverride } from "@/lib/ipc/dureProjectAccounts";
import { hubSessionAccountResult } from "@/lib/ipc/system";
import { getManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import { isMainWindow } from "@/lib/workspace/window/windows";

export function useHubSessionAccount(): void {
	useEffect(() => {
		if (!isMainWindow()) return;
		const answer = createHubSessionAccountAnswerer({
			...sessionAccountReadPorts,
			authorizeManualMove: (backendProfileId, agentId, target, run) =>
				runWithManualMoveOverride(backendProfileId, agentId, target, run, {
					replace: false,
				}),
			switchAccount: ({ agentId, backendProfileId }, targetCredentialId, projectAccountsOverride) =>
				agentCredentialPort(agentId, backendProfileId).switch(targetCredentialId, {
					...(projectAccountsOverride ? { projectAccountsOverride } : {}),
				}),
			keepAccount: ({ agentId, backendProfileId }) => agentCredentialPort(agentId, backendProfileId).cancelPending(),
			switching: getManagedCredentialSwitchTransition,
			report: hubSessionAccountResult,
		});
		let disposed = false;
		const pending = listen<HubSessionAccountDispatch>(
			"hub://session-account",
			(event) => {
				void answer(event.payload);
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
