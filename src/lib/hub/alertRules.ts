/**
 * The person's alert rules, for the alerts the backend's hub raises itself
 * while the app is closed (#1246 S3), from the Notifications settings the
 * desktop applies to its own alerts (`agentAttentionNotifier.ts`):
 * - whether the finished turns of agents another agent manages alert too:
 *   no switch sets it since a finished turn alerts nothing by itself
 *   (#3124), so it is off, as it was by default; hubs still take it;
 * - whether agents' messages (`dure notify`) reach the phones: "Messages from
 *   agents" under the master switch, so turning notifications off on the
 *   computer stops them on the phone too (#1246 S3 PR 8c).
 *
 * The hub keeps the last rules it was told, and this app's may have changed
 * since, so the first reading always goes. After that only a change goes.
 */

import type { HubAlertRules } from "@/lib/ipc/system";
import { DEFAULT_NOTIFY_PREFS } from "@/lib/settings/notifyPrefs";
import { useStore } from "@/store";

/** Where the rules go. Injected so a test runs without Tauri. */
type AlertRulesSink = (rules: HubAlertRules) => Promise<void>;

/** The rules as the person set them now. */
export function currentHubAlertRules(): HubAlertRules {
	const prefs = { ...DEFAULT_NOTIFY_PREFS, ...useStore.getState().notifyPrefs };
	return {
		managedAgentDone: false,
		agentMessages: prefs.enabled && prefs.agentMessage,
	};
}

/** Tells `send` the rules now and on each change, until cleanup. */
export function publishHubAlertRules(send: AlertRulesSink): () => void {
	let told: HubAlertRules | undefined;
	const tell = () => {
		const rules = currentHubAlertRules();
		if (
			told?.managedAgentDone === rules.managedAgentDone &&
			told.agentMessages === rules.agentMessages
		)
			return;
		told = rules;
		send(rules).catch((error) => {
			console.warn("[hub] could not publish the alert rules", error);
		});
	};
	tell();
	return useStore.subscribe((state, previous) => {
		if (state.notifyPrefs !== previous.notifyPrefs) tell();
	});
}
