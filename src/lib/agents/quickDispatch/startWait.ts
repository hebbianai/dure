// What a start waits for, as its backend tells it (#2617).
//
// The window that runs a start asks for it while the start goes on, and keeps
// the answer only here: it is for showing, and nothing is decided by it. The
// other windows show the line without it.
import { useSyncExternalStore } from "react";

import { t } from "@/lib/i18n";
import { canonicalAddAgentRunIdempotencyKey } from "@/lib/ipc/dureAgentRun";
import { createDureBackendRequester, dureBackendCapabilityMissing } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";

import { type QuickDispatchStart, SLOW_START_MS } from "./quickDispatchNotice";

/** Claude's chat runtime, which is downloaded once on each computer. */
export interface StartDownload {
	receivedBytes: number;
	/** Missing when the backend doesn't know it. */
	totalBytes?: number;
}

/** The first answer comes just before the line would say what may take long. */
const ASK_FROM_MS = SLOW_START_MS - 2_000;
/** How often it is asked. Over SSH every question is a login of its own while
 *  the start's request is under way, so it is asked less often there. */
const ASK_EVERY_MS = 3_000;
const ASK_EVERY_MS_OVER_SSH = 15_000;
/** A number that nobody confirms for this long is not shown any longer. */
const LATE_MS = 10_000;
/** Above any runtime. A larger number is none of one. */
const MAX_BYTES = 1024 ** 3;

const CAPABILITY = "agent_spawn.wait_observation.v1";

const isBytes = (value: unknown): value is number =>
	Number.isSafeInteger(value) && (value as number) >= 0 && (value as number) <= MAX_BYTES;

/** The download in a status answer, or null: for a start that waits for
 *  nothing, and for a wait this app doesn't know. */
export function startDownload(status: unknown): StartDownload | null {
	const waitingFor = (status as { waitingFor?: unknown } | null)?.waitingFor;
	if (typeof waitingFor !== "object" || waitingFor === null) return null;
	const { kind, receivedBytes, totalBytes } = waitingFor as Record<string, unknown>;
	if (kind !== "claude_chat_runtime" || !isBytes(receivedBytes)) return null;
	return isBytes(totalBytes) && totalBytes >= receivedBytes && totalBytes > 0
		? { receivedBytes, totalBytes }
		: { receivedBytes };
}

/** The sentence after "Starting the agent…": what it downloads, or what it may
 *  have to. Null once it has downloaded, and for a start that takes no longer
 *  than any other. */
export function startDetail(start: QuickDispatchStart, download: StartDownload | null | undefined): string | null {
	if (download) return t("agents.quickDispatch.progress.downloadingClaude");
	if (download === null || !start.mayDownloadClaude) return null;
	return t(
		start.host === null
			? "agents.quickDispatch.progress.firstClaudeChat"
			: "agents.quickDispatch.progress.firstClaudeChatThere",
	);
}

let downloads: ReadonlyMap<string, StartDownload | null> = new Map();
const listeners = new Set<() => void>();

function publish(next: ReadonlyMap<string, StartDownload | null>) {
	downloads = next;
	for (const listener of listeners) listener();
}

/** A start that has downloaded keeps its place in the map with null. */
function setDownload(intentId: string, download: StartDownload | null) {
	const known = downloads.get(intentId);
	if (download === null ? !known : known?.receivedBytes === download.receivedBytes && known.totalBytes === download.totalBytes) {
		return;
	}
	publish(new Map(downloads).set(intentId, download));
}

function forget(intentId: string) {
	if (!downloads.has(intentId)) return;
	const next = new Map(downloads);
	next.delete(intentId);
	publish(next);
}

const subscribe = (listener: () => void) => {
	listeners.add(listener);
	return () => void listeners.delete(listener);
};

/** What the starts that this window runs download, by their intent. Null is a
 *  start that did and doesn't now, so nothing more has to be said about it. */
export const useStartDownloads = (): ReadonlyMap<string, StartDownload | null> =>
	useSyncExternalStore(subscribe, () => downloads);

const request = createDureBackendRequester({
	invalidResponseCode: "agent_run_response_invalid",
	invalidResponseMessage: t("ipc.dureRun.invalidResponse"),
	backendChangedCode: "agent_run_backend_changed",
	backendChangedMessage: t("ipc.dureBackend.generationChanged"),
	requestFailedCode: "agent_run_transport_failed",
	requestFailedMessage: t("ipc.dureRun.requestFailed"),
});

/** The backend's status of this start, with what it waits for. */
const askStatus = async (intentId: string, authority: DureBackendRouteAuthorityV1): Promise<unknown> =>
	(
		await request(
			"agent_spawn.status",
			{
				schemaVersion: 1,
				idempotencyKey: canonicalAddAgentRunIdempotencyKey(intentId),
				observeWait: true,
			},
			{ kind: "exact", authority },
		)
	).result;

/** Asks what a start waits for until the returned function is called, at the
 *  backend that `route` names then. No number outlives an answer that fails or
 *  doesn't come, and a backend that can't tell isn't asked again. */
export function watchStartDownload(
	intentId: string,
	route: () => DureBackendRouteAuthorityV1,
	ask: typeof askStatus = askStatus,
): () => void {
	let ended = false;
	let timer: ReturnType<typeof setTimeout>;
	const next = async () => {
		const authority = route();
		const late = setTimeout(() => setDownload(intentId, null), LATE_MS);
		try {
			const status = await ask(intentId, authority);
			if (ended) return;
			setDownload(intentId, startDownload(status));
		} catch (cause) {
			if (ended) return;
			setDownload(intentId, null);
			if (dureBackendCapabilityMissing(cause, CAPABILITY)) return;
		} finally {
			clearTimeout(late);
		}
		timer = setTimeout(
			() => void next(),
			authority.target.source === "ssh" ? ASK_EVERY_MS_OVER_SSH : ASK_EVERY_MS,
		);
	};
	timer = setTimeout(() => void next(), ASK_FROM_MS);
	return () => {
		ended = true;
		clearTimeout(timer);
		forget(intentId);
	};
}
