// Follows a terminal whose view is released: its state, its folder and what it
// asks the person for, and no pictures. The pane that would show it owns the
// watch, so a terminal has either a view or a watch, never both.
import {
	semanticObserverFailureEvidence,
	semanticObserverRetry,
} from "@/lib/agents/managedAgentSemanticObserverRetry";
import type { TerminalEvent } from "@/contracts/terminalStateProtocol";
import { isHmuxSessionFailureError } from "@/lib/hmux/failure/sessionFailure";
import { hmux } from "@/lib/ipc";
import { createKeyedConcurrencyLimit } from "@/lib/scheduling/keyedConcurrencyLimit";
import {
	createTerminalViewportEventCursor,
	observeTerminalViewportEventHighWater,
	reduceTerminalViewportEvent,
} from "@/lib/terminal/state/terminalViewportEventCursor";
import {
	decodeHmuxSessionExitReceipt,
	type HmuxSessionExitReceipt,
	type StructuredTerminalAdapterRecord,
	type StructuredTerminalCarrierRecord,
} from "@/lib/terminal/structuredTerminalRecord";
import { attachStructuredTerminalRecords } from "@/lib/terminal/structuredTerminalRecordAdapter";
import type { HmuxPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import type { SshHostConfig } from "@/types";

export interface ReleasedTerminalWatchRequest {
	/** The pane's own surface, as its view attaches it: whoever asks for the
	 * pane's attachment or closes the pane finds this one. */
	readonly surfaceId: string;
	readonly binding: HmuxPaneBindingV1;
	readonly sshHosts: () => readonly SshHostConfig[];
	readonly onEvent: (event: TerminalEvent) => void;
	/** The title as it is when the watch connects. */
	readonly onTitle: (title: string) => void;
	/** The Host's facts about the session, each from this attachment's epoch. */
	readonly onFact: (
		record: StructuredTerminalAdapterRecord,
		terminalEpoch: string,
	) => void;
	readonly onExit: (receipt: HmuxSessionExitReceipt) => void;
	/** A connection ended or begins: what it said last no longer holds. */
	readonly onConnecting: () => void;
}

/** At the start of the app every terminal of every Space not opened yet is
 * watched at once. Each server has its own line: one that doesn't answer
 * holds up no other. */
const attachInTurn = createKeyedConcurrencyLimit(4);

/** Reads one attachment to its end. Resolves once the session exited and
 * throws when the connection has to be made again. */
async function follow(
	request: ReleasedTerminalWatchRequest,
	observerId: string,
	signal: AbortSignal,
	attached: () => void,
): Promise<void> {
	const attachment = await attachInTurn(request.binding.hostId, () =>
		attachStructuredTerminalRecords({
			observerId,
			surfaceId: request.surfaceId,
			access: "alerts",
			takesExit: true,
			binding: request.binding,
			sshHosts: request.sshHosts(),
			signal,
			isCurrent: () => !signal.aborted,
			requireInitialViewportFrame: true,
		}),
	);
	let cursor = createTerminalViewportEventCursor();
	/** True once the session exited. */
	const consume = (carrier: StructuredTerminalCarrierRecord): boolean => {
		if (carrier.kind === "failure") throw new Error(carrier.reason);
		if (carrier.kind === "terminal") {
			const { terminalEpoch, body } = carrier.decoded.record;
			if (body.case === "viewportFrame") {
				// The first frame says which events were there before. The one that
				// comes with the exit can be older than the last event.
				if (cursor.terminalEpoch === null) {
					cursor = observeTerminalViewportEventHighWater(
						cursor,
						terminalEpoch,
						body.value.throughEventId,
					);
				}
				if (body.value.title !== undefined) request.onTitle(body.value.title);
			} else if (body.case === "event") {
				const next = reduceTerminalViewportEvent(
					cursor,
					terminalEpoch,
					body.value,
				);
				if (next.status === "reattach_required") {
					throw new Error(next.reason ?? "terminal event diverged");
				}
				cursor = next.cursor;
				if (next.status === "applied") request.onEvent(next.event);
			}
			return false;
		}
		const { record } = carrier;
		if (record.kind === "closed") {
			throw new Error(record.code ?? record.message ?? "closed");
		}
		if (record.kind === "control") {
			if (record.body?.kind === "exit") {
				request.onExit(decodeHmuxSessionExitReceipt(record.body.payload));
				return true;
			}
			if (record.body?.kind === "error") {
				throw new Error(record.body.message ?? "terminal Host error");
			}
			return false;
		}
		request.onFact(record, attachment.terminalEpoch);
		return false;
	};
	for (const record of attachment.startDelivery()) {
		if (consume(record)) return;
	}
	attached();
	while (!signal.aborted) {
		const record = await attachment.readRecord();
		if (signal.aborted || consume(record)) return;
	}
}

/** Watches until the session exits, is gone or the returned stop runs. The
 * stop settles once the native side let go of the terminal. */
export function watchReleasedTerminal(
	request: ReleasedTerminalWatchRequest,
): () => Promise<void> {
	const abort = new AbortController();
	let detach = () => Promise.resolve();
	let failures = 0;
	let timer: ReturnType<typeof setTimeout> | undefined;
	const connect = async () => {
		request.onConnecting();
		const observerId = `released-terminal-${crypto.randomUUID()}`;
		let detached: Promise<void> | undefined;
		// An attach can fail after the native side accepted it; an unknown id is
		// harmless there.
		const detachThis = () =>
			(detached ??= hmux
				.detachStructuredTerminal(observerId)
				.catch(() => undefined));
		detach = detachThis;
		try {
			await follow(request, observerId, abort.signal, () => {
				failures = 0;
			}).finally(detachThis);
		} catch (cause) {
			if (abort.signal.aborted) return;
			request.onConnecting();
			const evidence = semanticObserverFailureEvidence(cause);
			const retry = semanticObserverRetry(failures);
			// What is left to say about such a session the pane says itself, once
			// it shows its terminal again.
			if (
				isHmuxSessionFailureError(cause) ||
				evidence.retiredSource ||
				evidence.retryDirective === "never" ||
				retry.exhausted
			) {
				return;
			}
			failures += 1;
			timer = setTimeout(() => void connect(), retry.delayMs);
		}
	};
	void connect();
	return () => {
		abort.abort();
		clearTimeout(timer);
		return detach();
	};
}
