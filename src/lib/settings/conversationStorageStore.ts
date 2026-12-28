// Window-wide state for Settings → Storage: Agent conversations (#4898).
//
// Keeps the latest backend report across settings dialog opens so reopening
// within 24 hours shows the snapshot immediately without walking disk again,
// while deduplicating concurrent cached reads and measurements.

import {
	CONVERSATION_MEASURE_TIME_LIMIT_MS,
	CONVERSATION_POST_REMOVE_MEASURE_TIME_LIMIT_MS,
	CONVERSATION_REMOVE_TIME_LIMIT_MS,
	type ConversationStorageReport,
	inspectConversationStorage,
	removeProjectOldConversations,
} from "@/lib/ipc/dureStorage";
import { shouldMeasureConversationsOnOpen } from "@/lib/settings/conversationStorage";
import { createValueStore } from "@/lib/state/broadcast";

export interface LastConversationRemoval {
	readonly projectId: string;
	readonly projectName: string;
	readonly removedConversations: number;
	readonly removedFiles: number;
	readonly freedBytes: number;
	readonly keptConversations: number;
	readonly remainingConversations: number;
	readonly unverifiedTerminals: boolean;
	readonly failedConversations: number;
	readonly errors: readonly string[];
}

type ConversationStorageState =
	| { readonly status: "idle"; readonly report?: ConversationStorageReport }
	| {
			readonly status: "loading";
			readonly report?: ConversationStorageReport;
			readonly lastRemoval?: LastConversationRemoval;
	  }
	| {
			readonly status: "measuring";
			readonly report?: ConversationStorageReport;
			readonly lastRemoval?: LastConversationRemoval;
	  }
	| {
			readonly status: "removing";
			readonly removingProjectId: string;
			readonly removingProjectName: string;
			readonly report: ConversationStorageReport;
	  }
	| {
			readonly status: "ready";
			readonly report: ConversationStorageReport;
			readonly lastRemoval?: LastConversationRemoval;
	  }
	| {
			readonly status: "error";
			readonly errorKind: "measure" | "remove";
			readonly message: string;
			readonly report?: ConversationStorageReport;
			readonly lastRemoval?: LastConversationRemoval;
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
	const previous = store.get();
	const lastRemoval = "lastRemoval" in previous ? previous.lastRemoval : undefined;
	store.set({ status: "loading", report: previous.report, lastRemoval });
	const run = inspectConversationStorage({ mode: "cached" })
		.then((cached) => {
			if (!shouldMeasureConversationsOnOpen(cached, nowMs)) {
				store.set({ status: "ready", report: cached, lastRemoval });
				return;
			}
			store.set({ status: "measuring", report: cached, lastRemoval });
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
				errorKind: "measure",
				message: errorMessage(cause),
				report: store.get().report,
				lastRemoval,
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
				errorKind: "measure",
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

/** Removes old (>14d) unprotected conversations of one registered project
 * after explicit confirmation in Settings → Storage. Never removes against a
 * missing or stopped-early snapshot, and binds the request to the measurement
 * timestamp, conversation count, and providers shown in the confirmation. */
export function removeConversationStorageProject(
	projectId: string,
	projectName: string,
): Promise<void> {
	if (inFlight) return inFlight;
	const previous = store.get().report;
	const snapshot = previous?.snapshot;
	if (!previous || !snapshot || snapshot.stoppedEarly) return Promise.resolve();
	const project = snapshot.projects.find(
		(entry) => entry.projectId === projectId,
	);
	if (!project || project.oldConversationCount <= 0) return Promise.resolve();
	const providers = project.providers
		.filter((entry) => entry.oldConversationCount > 0)
		.map((entry) => entry.provider);
	if (providers.length === 0) return Promise.resolve();
	store.set({
		status: "removing",
		removingProjectId: projectId,
		removingProjectName: projectName,
		report: previous,
	});
	const run = removeProjectOldConversations({
		projectId,
		measuredAtMs: snapshot.measuredAtMs,
		expectedConversations: project.oldConversationCount,
		providers,
		removeTimeLimitMs: CONVERSATION_REMOVE_TIME_LIMIT_MS,
		timeLimitMs: CONVERSATION_POST_REMOVE_MEASURE_TIME_LIMIT_MS,
	})
		.then((result) => {
			store.set({
				status: "ready",
				report: result.report,
				lastRemoval: {
					projectId,
					projectName,
					removedConversations: result.removedConversations,
					removedFiles: result.removedFiles,
					freedBytes: result.freedBytes,
					keptConversations: result.keptConversations,
					remainingConversations: result.remainingConversations,
					unverifiedTerminals: result.unverifiedTerminals,
					failedConversations: result.failedConversations,
					errors: result.errors,
				},
			});
		})
		.catch((cause) => {
			store.set({
				status: "error",
				errorKind: "remove",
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
