import {
	type NativeAgentChatSnapshot,
	type NativeTranscriptReadFailure,
	nativeTranscriptReadFailure,
} from "@/lib/agents/chat/nativeAgentChat";
import {
	followNativeTranscript,
	readFollowedTranscript,
	readsFurther,
} from "@/lib/agents/chat/nativeTranscriptFollow";
import {
	followProviderConversationTranscript,
	type NewerTranscriptCursor,
	type ProviderConversationActivity,
	type ProviderTranscriptFollowMessage,
	readProviderConversationTranscript,
} from "@/lib/ipc/conversations";

/** The provider conversation one owner's transcript is read from. */
export interface NativeTranscriptSource {
	readonly provider: string;
	readonly conversationId: string;
}

/** How this window reads and follows provider transcripts. */
export interface NativeTranscriptReadIo {
	read(
		source: NativeTranscriptSource,
		after?: NewerTranscriptCursor,
	): Promise<ProviderConversationActivity>;
	follow(
		source: NativeTranscriptSource,
		onMessage: (message: ProviderTranscriptFollowMessage) => void,
	): Promise<() => void>;
}

/** The whole read a view asked for: at a refresh cursor, fenced to the Host
 * completion count it moved at. */
interface WantedRead {
	readonly source: NativeTranscriptSource;
	readonly cursor: string;
	readonly turnCompletedCount: string | undefined;
}

interface Entry {
	snapshot?: NativeAgentChatSnapshot;
	/** Why the newest whole read failed; cleared by one that succeeds. */
	readFailure?: NativeTranscriptReadFailure;
	/** The whole read that failure is of: another object for each that fails. */
	failed?: { readonly cursor: string };
	retainers: number;
	wanted?: WantedRead;
	/** The whole read in flight. The same cursor can come around again. */
	reading?: WantedRead;
	/** Work began after the newest whole read was asked for. */
	outdated?: boolean;
	followers: number;
	endFollow?: () => void;
}

/** One window's reads of native terminal Agents' provider transcripts: per
 * conversation owner (`nativeAgentChatOwnerKey`), the newest read, whether
 * the newest attempt failed, and the follow that keeps it current while the
 * Agent works. Every surface that shows the conversation in this window (a
 * pane, a Work column) keeps the entry while it shows it and reads through
 * it, so the conversation is read once per refresh cursor and followed once,
 * however many surfaces show it. */
export class NativeTranscriptReads {
	private readonly entries = new Map<string, Entry>();
	private readonly listeners = new Set<() => void>();

	constructor(private readonly io: NativeTranscriptReadIo) {}

	subscribe = (listener: () => void) => {
		this.listeners.add(listener);
		return () => {
			this.listeners.delete(listener);
		};
	};

	snapshot(ownerKey: string): NativeAgentChatSnapshot | undefined {
		return this.entries.get(ownerKey)?.snapshot;
	}

	readFailure(ownerKey: string): NativeTranscriptReadFailure | undefined {
		return this.entries.get(ownerKey)?.readFailure;
	}

	/** The whole read `readFailure` is of, by the refresh cursor it was asked
	 * at, and another object for each read that fails: a surface tells a
	 * failure it saw come in from one an earlier read left behind. */
	failedRead(ownerKey: string): { readonly cursor: string } | undefined {
		return this.entries.get(ownerKey)?.failed;
	}

	/** Keeps `ownerKey`'s reads while a surface shows its conversation; the
	 * last surface to let go drops them and ends their follow. */
	retain(ownerKey: string): () => void {
		const entry = this.entries.get(ownerKey) ?? {
			readFailure: undefined,
			retainers: 0,
			followers: 0,
		};
		entry.retainers += 1;
		this.entries.set(ownerKey, entry);
		return once(() => {
			entry.retainers -= 1;
			if (entry.retainers > 0 || this.entries.get(ownerKey) !== entry) return;
			entry.endFollow?.();
			entry.endFollow = undefined;
			this.entries.delete(ownerKey);
		});
	}

	/** The whole newest read at `cursor`, once however many views ask; a
	 * read for an older cursor that answers late is dropped. */
	readAt(ownerKey: string, wanted: WantedRead) {
		const entry = this.entries.get(ownerKey);
		if (!entry) return;
		if (
			entry.reading?.cursor === wanted.cursor ||
			(entry.wanted?.cursor === wanted.cursor &&
				entry.snapshot?.cursor === wanted.cursor &&
				!entry.failed &&
				!entry.outdated)
		) {
			return;
		}
		// Work can start and stop without a new completed turn. Give each
		// refresh its own identity even when the idle cursor repeats.
		entry.wanted = { ...wanted };
		entry.outdated = false;
		void this.readWhole(ownerKey, entry);
	}

	/** The Agent began to work: the kept read may lack what it writes now,
	 * also when no view reads meanwhile (its pane shows the terminal) and the
	 * work ends at the same count. The next `readAt` reads again. */
	workBegan(ownerKey: string) {
		const entry = this.entries.get(ownerKey);
		if (entry) entry.outdated = true;
	}

	/** Follows `ownerKey`'s transcript while any view on screen asks to. */
	follow(ownerKey: string, source: NativeTranscriptSource): () => void {
		const entry = this.entries.get(ownerKey);
		if (!entry) return () => {};
		entry.followers += 1;
		if (!entry.endFollow) {
			const endFollow = followNativeTranscript({
				follow: (onMessage) => this.io.follow(source, onMessage),
				read: (whole) => this.readFollowed(ownerKey, entry, source, whole),
				// A follow that ended on its own (its file went away, the
				// desktop refused it) leaves room for the next view's.
				onEnded: () => {
					if (entry.endFollow === endFollow) entry.endFollow = undefined;
				},
			});
			entry.endFollow = endFollow;
		}
		return once(() => {
			entry.followers -= 1;
			if (entry.followers > 0) return;
			entry.endFollow?.();
			entry.endFollow = undefined;
		});
	}

	private async readWhole(ownerKey: string, entry: Entry) {
		const wanted = entry.wanted;
		if (!wanted) return;
		entry.reading = wanted;
		const current = () =>
			this.entries.get(ownerKey) === entry && entry.reading === wanted;
		try {
			const read = await this.io.read(wanted.source);
			if (!current()) return;
			// A follow may have joined past this read while it was on its way:
			// the rows already shown stay, at the cursor this read answers.
			const shown = entry.snapshot?.transcript;
			const transcript = shown && readsFurther(shown, read) ? shown : read;
			this.update(entry, {
				snapshot: {
					transcript,
					turnCompletedCount: wanted.turnCompletedCount,
					cursor: wanted.cursor,
				},
				readFailure: undefined,
				failed: undefined,
			});
		} catch (error) {
			if (current()) {
				this.update(entry, {
					readFailure: nativeTranscriptReadFailure(error),
					failed: { cursor: wanted.cursor },
				});
			}
		} finally {
			if (entry.reading === wanted) entry.reading = undefined;
		}
	}

	/** A followed change: what was appended since the newest read, or with no
	 * read yet (a new conversation's transcript was not written when the
	 * cursor moved) the whole read at the cursor the views want. A read that
	 * answers after a newer one is dropped. */
	private async readFollowed(
		ownerKey: string,
		entry: Entry,
		source: NativeTranscriptSource,
		whole: boolean,
	) {
		if (this.entries.get(ownerKey) !== entry) return;
		const base = entry.snapshot;
		if (!base) {
			if (entry.reading === undefined) await this.readWhole(ownerKey, entry);
			return;
		}
		const read = (after?: NewerTranscriptCursor) => this.io.read(source, after);
		const transcript = whole
			? await read()
			: await readFollowedTranscript(base.transcript, read);
		if (entry.snapshot !== base || transcript === base.transcript) return;
		this.update(entry, {
			snapshot: { ...base, transcript },
			readFailure: undefined,
			failed: undefined,
		});
	}

	private update(entry: Entry, patch: Partial<Entry>) {
		Object.assign(entry, patch);
		for (const listener of this.listeners) listener();
	}
}

function once(release: () => void): () => void {
	let released = false;
	return () => {
		if (released) return;
		released = true;
		release();
	};
}

/** This window's transcript reads. */
export const nativeTranscriptReads = new NativeTranscriptReads({
	read: ({ provider, conversationId }, after) =>
		readProviderConversationTranscript(provider, conversationId, {
			includeTools: true,
			after,
		}),
	follow: ({ provider, conversationId }, onMessage) =>
		followProviderConversationTranscript(provider, conversationId, onMessage),
});
