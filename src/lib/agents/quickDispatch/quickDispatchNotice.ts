import {
	canRetryQuickDispatchFailure,
	type QuickDispatchIntentV1,
} from "./quickDispatchIntent";
import { isRuntimeRoomRefusal } from "./quickDispatchFailure";

/** After this long a start says what can make it long. */
export const SLOW_START_MS = 10_000;
/** A failure from before this window opened, as after a reload, is still news
 *  for this long. Older ones wait in New agent. */
const RECENT_FAILURE_MS = 10 * 60_000;

/** What the app says about the starts in its journal, above everything else. */
export type QuickDispatchNotice =
	| {
			kind: "starting";
			intentId: string;
			/** The SSH host it starts on; null for this computer. */
			hostId: string | null;
			worktree: boolean;
			/** It starts a Claude Chat and has been at it for a while: the first
			 *  one on a computer downloads Claude's chat runtime there. */
			mayDownloadClaude: boolean;
	  }
	| {
			kind: "failed";
			intentId: string;
			message: string;
			/** Whether New agent offers to start it again. */
			retry: boolean;
	  };

const newest = (intents: readonly QuickDispatchIntentV1[]): QuickDispatchIntentV1 | undefined =>
	intents[intents.length - 1];

/** The newest start under way, or undefined. */
export const newestStart = (intents: readonly QuickDispatchIntentV1[]) =>
	newest(intents.filter(({ state }) => state === "pending"));

/** The newest start under way and the newest one that failed, in the journal's
 *  own words: it outlives a reload and every window reads the same one. */
export function quickDispatchNotices(
	intents: readonly QuickDispatchIntentV1[],
	{
		nowMs,
		openedAtMs,
		hidden,
		claudeChat,
	}: {
		nowMs: number;
		/** When this window opened. */
		openedAtMs: number;
		/** Failures the person closed here. */
		hidden: ReadonlySet<string>;
		/** Whether New agent starts Claude in a Chat. */
		claudeChat: boolean;
	},
): QuickDispatchNotice[] {
	const notices: QuickDispatchNotice[] = [];
	const failed = newest(
		intents.filter(
			({ intentId, state, failure }) =>
				state === "failed" &&
				failure !== undefined &&
				!hidden.has(intentId) &&
				failure.atMs >= openedAtMs - RECENT_FAILURE_MS,
		),
	);
	if (failed?.failure) {
		notices.push({
			kind: "failed",
			intentId: failed.intentId,
			message: failed.failure.message,
			retry:
				canRetryQuickDispatchFailure(failed.failure) &&
				!isRuntimeRoomRefusal(failed.failure.code),
		});
	}
	const pending = newestStart(intents);
	if (pending) {
		notices.push({
			kind: "starting",
			intentId: pending.intentId,
			hostId: pending.remoteTarget?.hostId ?? null,
			worktree: pending.useWorktree !== false,
			mayDownloadClaude:
				claudeChat &&
				pending.providerId === "claude" &&
				nowMs - pending.createdAtMs >= SLOW_START_MS,
		});
	}
	return notices;
}
