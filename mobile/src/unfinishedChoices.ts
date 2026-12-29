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

/** Separate idempotency keys for the resume and post steps of "Go on" so a
 * definite failure in one step mints a fresh ID on retry without re-running
 * an already-succeeded resume or duplicating an unsure send (#4859). */
export interface GoOnIds {
	readonly resumeId: string;
	readonly postId: string;
}

export interface GoOnFailure {
	readonly failed: string;
	/** Clear `resumeId` before retrying (definite resume `failed`/`refused`, not a lost answer). */
	readonly clearResumeId?: boolean;
	/** Clear `postId` before retrying: `"definite"` clears unconditionally (backend confirmed
	 * this exact ID was rejected), while `"if_not_unsure"` preserves an ID that an earlier
	 * attempt left `postUnsure` so offline or pre-write-refused retries never post duplicates. */
	readonly clearPostId?: false | "if_not_unsure" | "definite";
	/** True when this attempt sent a post whose confirmation was lost. */
	readonly postUnsure?: boolean;
}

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
	/** Runs a Go on action once per key while in flight or succeeded, keeping
	 * per-step idempotency IDs across lost/unsure failures and minting fresh
	 * IDs after definite failures. */
	runGoOn(
		key: string,
		action: (ids: GoOnIds) => Promise<GoOnFailure | undefined>,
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
	const goOnResumeIds = new Map<string, string>();
	const goOnPostIds = new Map<string, string>();
	const goOnPostUnsure = new Set<string>();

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
			const resumeId = goOnResumeIds.get(key) ?? newActionId();
			const postId = goOnPostIds.get(key) ?? newActionId();
			goOnResumeIds.set(key, resumeId);
			goOnPostIds.set(key, postId);
			putGoOn(key, "sending");
			let problem: GoOnFailure | undefined;
			try {
				problem = await action({ resumeId, postId });
			} catch {
				problem = { failed: "", postUnsure: true };
			}
			if (problem === undefined) {
				goOnResumeIds.delete(key);
				goOnPostIds.delete(key);
				goOnPostUnsure.delete(key);
				putGoOn(key, "sent");
				port.readAgain();
			} else {
				if (problem.clearResumeId) goOnResumeIds.delete(key);
				if (problem.postUnsure) goOnPostUnsure.add(key);
				if (
					problem.clearPostId === "definite" ||
					(problem.clearPostId === "if_not_unsure" && !goOnPostUnsure.has(key))
				) {
					goOnPostIds.delete(key);
					goOnPostUnsure.delete(key);
				}
				putGoOn(key, { failed: problem.failed });
			}
		},
	};
}
