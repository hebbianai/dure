// Window-wide state for Settings → Storage: Agent conversations (#4898).
//
// Keeps the latest backend report across settings dialog opens so reopening
// within 24 hours shows the snapshot immediately without walking disk again,
// while deduplicating concurrent cached reads and measurements.

import {
	CONVERSATION_MEASURE_TIME_LIMIT_MS,
	type ConversationStorageReport,
	inspectConversationStorage,
} from "@/lib/ipc/dureStorage";
import { shouldMeasureConversationsOnOpen } from "@/lib/settings/conversationStorage";
import { createValueStore } from "@/lib/state/broadcast";

type ConversationStorageState =
	| { readonly status: "idle"; readonly report?: ConversationStorageReport }
	| {
			readonly status: "loading";
			readonly report?: ConversationStorageReport;
	  }
	| {
			readonly status: "measuring";
			readonly report?: ConversationStorageReport;
	  }
	| {
			readonly status: "ready";
			readonly report: ConversationStorageReport;
	  }
	| {
			readonly status: "error";
			readonly message: string;
			readonly report?: ConversationStorageReport;
	  };

const store = createValueStore<ConversationStorageState>({ status: "idle" });

export const subscribeConversationStorage = store.subscribe;
export const getConversationStorageState = store.get;

let inFlight: Promise<void> | null = null;

function errorMessage(cause: unknown): string {
	return cause instanceof Error ? cause.message : String(cause);
}

/** Loads the cached snapshot when Storage opens; if none exists or it is older
 * than 24 hours, starts one bounded walk at background priority. */
export function openConversationStorage(
	nowMs: number = Date.now(),
): Promise<void> {
	if (inFlight) return inFlight;
	const previous = store.get().report;
	store.set({ status: "loading", report: previous });
	const run = inspectConversationStorage({ mode: "cached" })
		.then((cached) => {
			if (!shouldMeasureConversationsOnOpen(cached, nowMs)) {
				store.set({ status: "ready", report: cached });
				return;
			}
			store.set({ status: "measuring", report: cached });
			return inspectConversationStorage({
				mode: "measure",
				timeLimitMs: CONVERSATION_MEASURE_TIME_LIMIT_MS,
			}).then((measured) => {
				store.set({ status: "ready", report: measured });
			});
		})
		.catch((cause) => {
			store.set({
				status: "error",
				message: errorMessage(cause),
				report: store.get().report,
			});
		})
		.finally(() => {
			inFlight = null;
		});
	inFlight = run;
	return run;
}

/** Explicitly starts one bounded background walk (Refresh button). */
export function refreshConversationStorage(): Promise<void> {
	if (inFlight) return inFlight;
	const previous = store.get().report;
	store.set({ status: "measuring", report: previous });
	const run = inspectConversationStorage({
		mode: "measure",
		timeLimitMs: CONVERSATION_MEASURE_TIME_LIMIT_MS,
	})
		.then((measured) => {
			store.set({ status: "ready", report: measured });
		})
		.catch((cause) => {
			store.set({
				status: "error",
				message: errorMessage(cause),
				report: previous,
			});
		})
		.finally(() => {
			inFlight = null;
		});
	inFlight = run;
	return run;
}

/** Tests only. */
export function resetConversationStorageStoreForTest(): void {
	inFlight = null;
	store.set({ status: "idle" });
}
