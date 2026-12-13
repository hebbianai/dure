import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import { createDureOrchestrationTransport } from "@/lib/ipc/dureOrchestration";
import type { InboxWakeReceiptV1 } from "@/lib/ipc/inboxWakeReceipt";
import { createKeyedConcurrencyLimit } from "@/lib/scheduling/keyedConcurrencyLimit";

/** An inbox wake, as an agent's conversation shows it. */
export interface InboxWakeV1 {
	/** The delivery its prompt names. */
	readonly reference: string;
	/** How many messages its prompt says it stands for. */
	readonly messages: number;
}

type ReadWake = (
	profileId: string,
	reference: string,
) => Promise<InboxWakeReceiptV1>;

/** What a read found: the messages, or nothing (the backend refused or
 * could not be reached). */
type Answer = InboxWakeReceiptV1 | undefined;

interface Kept {
	readonly answer: Answer;
	/** When to ask again: never for a wake whose messages are all recorded. */
	readonly staleAtMs: number;
}

/** The most wakes whose answers stay kept: those of the rows a timeline shows
 * again, and the last one of every agent in a list. */
const KEPT_WAKES = 1024;
/** Reads of one backend in flight at once. A list asks about the last wake of
 * every agent together, and a backend refuses what it has no room for. */
const BACKEND_READ_LIMIT = 4;
/** How long an answer that may still change is kept: a refusal (an older
 * backend, one restarting) or a digest still missing messages. Rows a
 * timeline shows again within it ask nothing. */
const RETRY_AFTER_MS = 60_000;

/** What inbox wakes told agents about, read from the agent's backend once
 * per wake and kept for rows the timeline shows again. A written wake's
 * messages never change, so a complete answer is kept for good. */
export class InboxWakeReads {
	/** Least recently kept first. */
	private readonly kept = new Map<string, Kept>();
	private readonly reading = new Map<string, Promise<Answer>>();
	private readonly inTurn = createKeyedConcurrencyLimit(BACKEND_READ_LIMIT);

	constructor(
		private readonly readWake: ReadWake,
		private readonly now: () => number = Date.now,
	) {}

	/** The answer already read, so a row shown again starts with it. */
	known(profileId: string, { reference }: InboxWakeV1): Answer {
		return this.kept.get(wakeKey(profileId, reference))?.answer;
	}

	/** The wake's messages, or undefined when the backend gives none. */
	read(profileId: string, wake: InboxWakeV1): Promise<Answer> {
		const key = wakeKey(profileId, wake.reference);
		const kept = this.kept.get(key);
		if (kept && this.now() < kept.staleAtMs) {
			return Promise.resolve(kept.answer);
		}
		const started = this.reading.get(key);
		if (started) return started;
		const reading = this.inTurn(profileId, () =>
			this.readWake(profileId, wake.reference),
		)
			.then(
				(receipt): Answer => receipt,
				(): Answer => undefined,
			)
			.then((answer) => {
				this.keep(key, {
					answer,
					staleAtMs:
						answer && complete(wake, answer)
							? Number.POSITIVE_INFINITY
							: this.now() + RETRY_AFTER_MS,
				});
				return answer;
			})
			.finally(() => this.reading.delete(key));
		this.reading.set(key, reading);
		return reading;
	}

	private keep(key: string, kept: Kept) {
		this.kept.delete(key);
		this.kept.set(key, kept);
		for (const oldest of this.kept.keys()) {
			if (this.kept.size <= KEPT_WAKES) return;
			this.kept.delete(oldest);
		}
	}
}

/** Whether the backend has recorded all it will about a wake. A digest's
 * prompt reaches the agent a moment before the messages it was written for
 * are recorded with it; until then it names only its own. */
function complete(wake: InboxWakeV1, receipt: InboxWakeReceiptV1): boolean {
	return receipt.total >= Math.min(wake.messages, 2);
}

function wakeKey(profileId: string, reference: string): string {
	return JSON.stringify([profileId, reference]);
}

/** This window's reads. */
export const inboxWakeReads = new InboxWakeReads(
	async (profileId, reference) => {
		const route = await resolveSelectedDureBackendRouteAuthority(profileId);
		const transport = createDureOrchestrationTransport({ profileId });
		return (await transport.inspectWake(route, reference)).receipt;
	},
);
