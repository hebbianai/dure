/**
 * The person's alert choices, for the phone hub a full Host runs itself
 * (#2247): the alert rules, and the agents of that Host they muted.
 *
 * This computer's own hub hears both from its screen. A Host's hub has none,
 * so without this an agent muted here would still alert from there. The app
 * knows each Host by the backend profile its Agents run on, and tells it while
 * the connection to that backend is open: as it opens, since the Host may have
 * been told otherwise meanwhile, and on each change. The desktop side tells
 * only a backend that runs a Host's hub.
 */

import { agentManagerBackendProfileId } from "@/lib/agents/agentManagerLinkSync";
import { agentNotificationsMuted } from "@/lib/agents/agentNotificationMute";
import { backendFeedRetryDelayMs } from "@/lib/agents/backendProfileFeedWatch";
import { currentHubAlertRules } from "@/lib/hub/alertRules";
import type { HostAlertChoices } from "@/lib/ipc/system";
import { useStore } from "@/store";

/** Where one profile's choices go. Injected so a test runs without Tauri. */
type HostAlertChoicesSink = (
	profileId: string,
	choices: HostAlertChoices,
) => Promise<void>;

/** The choices as the person set them now, for the Agents on `profileId`. */
export function hostAlertChoices(profileId: string): HostAlertChoices {
	return {
		...currentHubAlertRules(),
		muted: useStore
			.getState()
			.agents.filter(
				(agent) =>
					agentNotificationsMuted(agent) &&
					agentManagerBackendProfileId(agent) === profileId,
			)
			.map((agent) => agent.id)
			.sort(),
	};
}

interface HostTeller {
	/** Tells the Host what changed since it was last told. */
	tell(): void;
	stop(): void;
}

function hostTeller(profileId: string, send: HostAlertChoicesSink): HostTeller {
	let told: string | undefined;
	let telling = false;
	let stopped = false;
	let failures = 0;
	let retry: ReturnType<typeof setTimeout> | undefined;
	// One request at a time, so a burst of changes is told once, as it ended.
	const tell = async () => {
		if (telling) return;
		telling = true;
		clearTimeout(retry);
		retry = undefined;
		try {
			while (!stopped) {
				const choices = hostAlertChoices(profileId);
				const next = JSON.stringify(choices);
				if (next === told) return;
				// Its answer may be lost after the Host took it: until one comes,
				// what the Host follows is not known.
				told = undefined;
				await send(profileId, choices);
				told = next;
				failures = 0;
			}
		} catch (error) {
			console.warn("[hub] could not tell a Host the alert choices", error);
			if (!stopped) {
				retry = setTimeout(() => void tell(), backendFeedRetryDelayMs(failures));
				failures += 1;
			}
		} finally {
			telling = false;
		}
	};
	return {
		tell: () => void tell(),
		stop: () => {
			stopped = true;
			clearTimeout(retry);
		},
	};
}

/** Tells each backend that `opened` names the choices, until `withdraw` names
 * it or `stop`. */
export function followHostAlertChoices(send: HostAlertChoicesSink): {
	opened(profileId: string): void;
	withdraw(profileId: string): void;
	stop(): void;
} {
	const hosts = new Map<string, HostTeller>();
	const withdraw = (profileId: string) => {
		hosts.get(profileId)?.stop();
		hosts.delete(profileId);
	};
	const unsubscribe = useStore.subscribe((state, previous) => {
		if (
			state.agents === previous.agents &&
			state.notifyPrefs === previous.notifyPrefs
		)
			return;
		for (const host of hosts.values()) host.tell();
	});
	return {
		opened: (profileId) => {
			withdraw(profileId);
			const host = hostTeller(profileId, send);
			hosts.set(profileId, host);
			host.tell();
		},
		withdraw,
		stop: () => {
			unsubscribe();
			for (const profileId of [...hosts.keys()]) withdraw(profileId);
		},
	};
}
