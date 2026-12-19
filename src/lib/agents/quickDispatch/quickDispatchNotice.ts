import { isRuntimeRoomRefusal } from "./quickDispatchFailure";
import {
	canRetryQuickDispatchFailure,
	type QuickDispatchIntentV1,
} from "./quickDispatchIntent";

/** After this long a start says what can make it long. */
export const SLOW_START_MS = 10_000;
/** A failure from before this window opened, as after a reload, is still news
 *  for this long. Older ones wait in New agent. */
const RECENT_FAILURE_MS = 10 * 60_000;

/** One start that is under way. */
export interface QuickDispatchStart {
	intentId: string;
	/** The SSH host it starts on, with its address for one that is no longer
	 *  registered; null for this computer. */
	host: { id: string; address: string } | null;
	worktree: boolean;
	/** It starts a Claude Chat and has been at it for a while: the first one on
	 *  a computer downloads Claude's chat runtime there. */
	mayDownloadClaude: boolean;
}

export interface QuickDispatchFailedStart {
	/** This failure. A start that is tried again and fails again has another. */
	key: string;
	message: string;
	/** Whether starting it again can help. New agent still has the request. */
	retry: boolean;
}

/** The starts under way in the journal, oldest first. It outlives a reload and
 *  every window reads the same one. `claudeChat` says whether New agent starts
 *  Claude in a Chat. */
export const quickDispatchStarts = (
	intents: readonly QuickDispatchIntentV1[],
	{ nowMs, claudeChat }: { nowMs: number; claudeChat: boolean },
): QuickDispatchStart[] =>
	intents
		.filter(({ state }) => state === "pending")
		.map(({ intentId, remoteTarget, useWorktree, providerId, createdAtMs, startedBy }) => ({
			intentId,
			host: remoteTarget ? { id: remoteTarget.hostId, address: remoteTarget.host } : null,
			worktree: useWorktree !== false,
			mayDownloadClaude:
				claudeChat &&
				providerId === "claude" &&
				// The app itself starts Terminal agents only.
				startedBy !== "app" &&
				nowMs - createdAtMs >= SLOW_START_MS,
		}));

/** The starts that failed and are news in a window that opened at `openedAtMs`. */
export const quickDispatchFailures = (
	intents: readonly QuickDispatchIntentV1[],
	openedAtMs: number,
): QuickDispatchFailedStart[] =>
	intents.flatMap(({ intentId, state, failure }) =>
		state === "failed" && failure && failure.atMs >= openedAtMs - RECENT_FAILURE_MS
			? [
					{
						key: `${intentId}:${failure.atMs}`,
						message: failure.message,
						retry: canRetryQuickDispatchFailure(failure) && !isRuntimeRoomRefusal(failure.code),
					},
				]
			: [],
	);

/** When the next of the starts becomes a slow one, or null. */
export function nextSlowStartMs(
	intents: readonly QuickDispatchIntentV1[],
	nowMs: number,
): number | null {
	const times = intents
		.filter(({ state }) => state === "pending")
		.map(({ createdAtMs }) => createdAtMs + SLOW_START_MS)
		.filter((at) => at > nowMs);
	return times.length === 0 ? null : Math.min(...times);
}
