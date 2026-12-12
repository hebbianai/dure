import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import { createDureOrchestrationTransport } from "@/lib/ipc/dureOrchestration";
import type { InboxWakeReceiptV1 } from "@/lib/ipc/inboxWakeReceipt";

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

/** The most wakes whose messages stay read for rows shown again. */
const KEPT_WAKES = 256;

/** What inbox wakes told agents about, read once per wake from the agent's
 * backend and kept for rows the timeline shows again. A written wake's
 * messages never change, so a kept answer stays right. */
export class InboxWakeReads {
	/** Least recently shown first. */
	private readonly kept = new Map<string, InboxWakeReceiptV1>();
	private readonly reading = new Map<string, Promise<InboxWakeReceiptV1>>();

	constructor(private readonly readWake: ReadWake) {}

	/** The messages already read, so a row shown again starts with them. */
	known(
		profileId: string,
		{ reference }: InboxWakeV1,
	): InboxWakeReceiptV1 | undefined {
		return this.kept.get(wakeKey(profileId, reference));
	}

	/** The wake's messages. A failed read is not kept, so a row shown again
	 * may try once more. */
	read(profileId: string, wake: InboxWakeV1): Promise<InboxWakeReceiptV1> {
		const key = wakeKey(profileId, wake.reference);
		const known = this.kept.get(key);
		if (known) return Promise.resolve(known);
		const started = this.reading.get(key);
		if (started) return started;
		const reading = this.readWake(profileId, wake.reference)
			.then((receipt) => {
				if (complete(wake, receipt)) this.keep(key, receipt);
				return receipt;
			})
			.finally(() => this.reading.delete(key));
		this.reading.set(key, reading);
		return reading;
	}

	private keep(key: string, receipt: InboxWakeReceiptV1) {
		this.kept.set(key, receipt);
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
