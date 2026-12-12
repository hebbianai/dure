/**
 * The person's alert rule, for the alerts the backend's hub raises itself
 * while the app is closed (#1246 S3): whether the finished turns of agents
 * another agent manages alert too. It is the Notifications setting the
 * desktop applies to its own alerts (`agentAttentionNotifier.ts`).
 *
 * The hub keeps the last rule it was told, and this app's may have changed
 * since, so the first reading always goes. After that only a change goes.
 */

import { DEFAULT_NOTIFY_PREFS } from "@/lib/settings/notifyPrefs";
import { useStore } from "@/store";

/** Where the rule goes. Injected so a test runs without Tauri. */
type AlertRulesSink = (managedAgentDone: boolean) => Promise<void>;

/** Tells `send` the rule now and on each change, until cleanup. */
export function publishHubAlertRules(send: AlertRulesSink): () => void {
	let told: boolean | undefined;
	const tell = () => {
		const { managedAgentDone } = {
			...DEFAULT_NOTIFY_PREFS,
			...useStore.getState().notifyPrefs,
		};
		if (managedAgentDone === told) return;
		told = managedAgentDone;
		send(managedAgentDone).catch((error) => {
			console.warn("[hub] could not publish the alert rule", error);
		});
	};
	tell();
	return useStore.subscribe((state, previous) => {
		if (state.notifyPrefs !== previous.notifyPrefs) tell();
	});
}
