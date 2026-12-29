/**
 * Phone actions on an unfinished-agent notice (#4859): durable per-episode
 * dismissal ("It's fine") via `DismissUnfinishedV1` and deduplicated "Go on"
 * execution with inline failure feedback.
 */

import { newActionId } from "./actionId";
import { invoke } from "./invokeCommand";

/** Rust `DismissUnfinishedOutcome`. */
export interface DismissUnfinishedAnswer {
	readonly outcome: "dismissed" | "refused" | "unavailable";
}

export type UnfinishedDismissState =
	| "sending"
	| "dismissed"
	| "refused"
	| "unavailable"
	| "not_reached";

export type UnfinishedGoOnState =
	| "sending"
	| "sent"
	| { readonly failed: string };

export interface UnfinishedChoices {
	/** Whether this phone has already dismissed `(hubId, agentId, episode)`. */
	isDismissed(hubId: string, agentId: string, episode: string): boolean;
	/** Current dismissal state for `(hubId, agentId, episode)`. */
	dismissState(
		hubId: string,
		agentId: string,
		episode: string,
	): UnfinishedDismissState | undefined;
	/** Durably dismisses `(agentId, episode)` on `hubId`. */
	dismiss(hubId: string, agentId: string, episode: string): Promise<void>;
	/** Current Go on state for `key`. */
	goOnState(key: string): UnfinishedGoOnState | undefined;
	/** Runs a Go on action once per key while in flight or succeeded, passing a
	 * stable `actionId` reused across retries for idempotent resume and post. */
	runGoOn(
		key: string,
		action: (actionId: string) => Promise<string | undefined>,
	): Promise<void>;
}

const dismissKey = (hubId: string, agentId: string, episode: string): string =>
	JSON.stringify([hubId, agentId, episode]);

const dismissUnfinished = (
	hubId: string,
	agentId: string,
	episode: string,
) =>
	invoke<DismissUnfinishedAnswer>("hub_dismiss_unfinished", {
		id: hubId,
		input: { agentId, episode },
	});

export function createUnfinishedChoices(port: {
	readonly changed: () => void;
	/** Refreshes the computers' catalogs after a dismissal or continuation. */
	readonly readAgain: () => void;
	readonly dismiss?: typeof dismissUnfinished;
}): UnfinishedChoices {
	const sendDismiss = port.dismiss ?? dismissUnfinished;
	const dismissals = new Map<string, UnfinishedDismissState>();
	const continuations = new Map<string, UnfinishedGoOnState>();
	const goOnActionIds = new Map<string, string>();

	const putDismiss = (key: string, state: UnfinishedDismissState) => {
		dismissals.set(key, state);
		port.changed();
	};
	const putGoOn = (key: string, state: UnfinishedGoOnState) => {
		continuations.set(key, state);
		port.changed();
	};

	return {
		isDismissed: (hubId, agentId, episode) =>
			dismissals.get(dismissKey(hubId, agentId, episode)) === "dismissed",
		dismissState: (hubId, agentId, episode) =>
			dismissals.get(dismissKey(hubId, agentId, episode)),
		async dismiss(hubId, agentId, episode) {
			const key = dismissKey(hubId, agentId, episode);
			const current = dismissals.get(key);
			if (current === "sending" || current === "dismissed") return;
			putDismiss(key, "sending");
			const outcome = await sendDismiss(hubId, agentId, episode).then(
				(answer) => answer.outcome,
				() => "not_reached" as const,
			);
			putDismiss(key, outcome);
			port.readAgain();
		},
		goOnState: (key) => continuations.get(key),
		async runGoOn(key, action) {
			const current = continuations.get(key);
			if (current === "sending" || current === "sent") return;
			const actionId = goOnActionIds.get(key) ?? newActionId();
			goOnActionIds.set(key, actionId);
			putGoOn(key, "sending");
			let problem: string | undefined;
			try {
				problem = await action(actionId);
			} catch {
				problem = "";
			}
			if (problem === undefined) {
				goOnActionIds.delete(key);
				putGoOn(key, "sent");
				port.readAgain();
			} else {
				putGoOn(key, { failed: problem });
			}
		},
	};
}
