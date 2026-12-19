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

import { SLOW_START_MS } from "./quickDispatchNotice";

/** Claude's chat runtime, which is downloaded once on each computer. */
export interface StartDownload {
	receivedBytes: number;
	/** Missing when the backend doesn't know it. */
	totalBytes?: number;
}

/** How often it is asked. Nothing shorter could be read. */
const ASK_EVERY_MS = 3_000;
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

let downloads: ReadonlyMap<string, StartDownload> = new Map();
const listeners = new Set<() => void>();

function setDownload(intentId: string, download: StartDownload | null) {
	const known = downloads.get(intentId);
	if (
		known?.receivedBytes === download?.receivedBytes &&
		known?.totalBytes === download?.totalBytes
	) {
		return;
	}
	const next = new Map(downloads);
	if (download) next.set(intentId, download);
	else next.delete(intentId);
	downloads = next;
	for (const listener of listeners) listener();
}

const subscribe = (listener: () => void) => {
	listeners.add(listener);
	return () => void listeners.delete(listener);
};

/** What the starts that this window runs download now, by their intent. */
export const useStartDownloads = (): ReadonlyMap<string, StartDownload> =>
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

/** Asks what a start waits for until the returned function is called. It
 *  begins when the start is a slow one, since a quick one waits for nothing
 *  worth a line. No number outlives an answer that fails, and a backend that
 *  can't tell isn't asked again. */
export function watchStartDownload(
	intentId: string,
	authority: DureBackendRouteAuthorityV1,
	ask: typeof askStatus = askStatus,
): () => void {
	let ended = false;
	let timer: ReturnType<typeof setTimeout>;
	const next = async () => {
		try {
			const status = await ask(intentId, authority);
			if (ended) return;
			setDownload(intentId, startDownload(status));
		} catch (cause) {
			if (ended) return;
			setDownload(intentId, null);
			if (dureBackendCapabilityMissing(cause, CAPABILITY)) return;
		}
		timer = setTimeout(() => void next(), ASK_EVERY_MS);
	};
	timer = setTimeout(() => void next(), SLOW_START_MS);
	return () => {
		ended = true;
		clearTimeout(timer);
		setDownload(intentId, null);
	};
}
