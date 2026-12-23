// What every surface of one window shares of a native terminal Agent's
// conversation, by the conversation's owner (`nativeAgentChatOwnerKey`): the
// prompts sent and not shown yet, a send on its way, a send that failed, and
// when the rest the agent is at began.
// The pane, a Work column and the quick message box's composer (#3098) send
// through the same composer; a prompt one of them sent is sent for all of
// them, so none offers Send for it again. The key names one conversation of
// one terminal generation, so a restarted agent starts empty.
import type { NativeAgentChatPendingPrompt } from "@/lib/agents/chat/nativeAgentChat";
import type { NativeAgentInputFailure } from "@/lib/agents/chat/nativeAgentInputFailure";

export interface NativeAgentChatOwned {
	/** The prompts sent, as the newest read left them. */
	readonly sent?: readonly NativeAgentChatPendingPrompt[];
	readonly sendError?: NativeAgentInputFailure;
	readonly sending?: boolean;
	/** When the rest the Host reports began, as the first surface that held
	 * the owner then saw it; none while the agent is not at rest. A surface
	 * that shows the conversation later joins that rest. */
	readonly idleSinceMs?: number;
}

const NONE: NativeAgentChatOwned = Object.freeze({});

interface Occurrence {
	values: NativeAgentChatOwned;
	holders: number;
}

/** One surface's hold on an owner's state. */
export interface NativeAgentChatOwner {
	/** Writes while the occurrence this was held in still lives: a late write
	 * of an owner nobody holds any more is dropped, also once its key is held
	 * again. */
	set(patch: NativeAgentChatOwned): void;
	release(): void;
}

/** One window's shared conversation state. The first surface to hold an
 * owner starts it empty, and the last to let go drops it. */
export class NativeAgentChatOwnedStates {
	private readonly occurrences = new Map<string, Occurrence>();
	private readonly listeners = new Set<() => void>();

	subscribe = (listener: () => void) => {
		this.listeners.add(listener);
		return () => {
			this.listeners.delete(listener);
		};
	};

	read(ownerKey: string): NativeAgentChatOwned {
		return this.occurrences.get(ownerKey)?.values ?? NONE;
	}

	hold(ownerKey: string): NativeAgentChatOwner {
		const occurrence = this.occurrences.get(ownerKey) ?? { values: NONE, holders: 0 };
		occurrence.holders += 1;
		this.occurrences.set(ownerKey, occurrence);
		let released = false;
		return {
			set: (patch) => {
				if (this.occurrences.get(ownerKey) !== occurrence) return;
				const keys = Object.keys(patch) as (keyof NativeAgentChatOwned)[];
				if (keys.every((key) => occurrence.values[key] === patch[key])) return;
				occurrence.values = { ...occurrence.values, ...patch };
				this.tell();
			},
			release: () => {
				if (released) return;
				released = true;
				occurrence.holders -= 1;
				if (occurrence.holders > 0 || this.occurrences.get(ownerKey) !== occurrence) return;
				this.occurrences.delete(ownerKey);
				this.tell();
			},
		};
	}

	private tell() {
		for (const listener of [...this.listeners]) listener();
	}
}

/** This window's shared conversation state. */
export const nativeAgentChatOwnedStates = new NativeAgentChatOwnedStates();
