// Read marks, gathered. Every team call is its own dial through the relay,
// so a conversation's marks go at most one per interval, each carrying the
// newest place read, and none while the window is hidden: a person who
// cannot see the window has not read what came. A place read here, or told
// read by another store, shows at once, and stays shown over any answer or
// news that has not caught up with it.
import type { TeamRefused, TeamReply } from "@/lib/team/client/contract";
import type {
	ConversationId,
	OrganizationId,
	TeamOutcome,
} from "@/lib/team/teamModel";

/** Whether the person can see the window, and news when that changes. */
export interface PageVisibility {
	visible(): boolean;
	onChange(listener: () => void): () => void;
}

/** The document's own visibility; with no document, always visible. */
export const documentVisibility: PageVisibility = {
	visible: () =>
		typeof document === "undefined" || document.visibilityState === "visible",
	onChange(listener) {
		if (typeof document === "undefined") return () => {};
		document.addEventListener("visibilitychange", listener);
		return () => document.removeEventListener("visibilitychange", listener);
	},
};

export interface ReadMarksOptions {
	/** Sends one mark: the host's reply or refusal, or undefined when the
	 * host could not be reached. Never rejects. */
	send(
		organization: OrganizationId,
		conversation: ConversationId,
		seq: number,
	): Promise<TeamReply | TeamRefused | undefined>;
	/** Shows the conversation read up to `seq`. */
	show(
		organization: OrganizationId,
		conversation: ConversationId,
		seq: number,
	): void;
	/** The host refused a mark: what shows read may not be. */
	refused(organization: OrganizationId): void;
	visibility: PageVisibility;
	/** The shortest time between two marks of one conversation. */
	intervalMs: number;
	/** The longest wait before trying a mark again after an unreachable host. */
	maxRetryMs: number;
}

interface Mark {
	organization: OrganizationId;
	conversation: ConversationId;
	/** The newest place read and not yet sent. */
	wanted?: number;
	/** Those waiting on the outcome of the mark that carries `wanted`. */
	waiting: ((outcome: TeamOutcome) => void)[];
	/** The newest place the host took, or on its way to it. */
	sent: number;
	/** The newest place shown read here, until a refusal. */
	shown?: number;
	sending: boolean;
	timer?: ReturnType<typeof setTimeout>;
	sentAt: number;
	/** How long after `sentAt` the next mark may go. */
	wait: number;
}

const UNREACHED: TeamOutcome = {
	taken: false,
	notice: { reason: "unavailable" },
};

export function createReadMarks(options: ReadMarksOptions) {
	const { visibility, intervalMs } = options;
	const marks = new Map<string, Mark>();
	let unsubscribe: (() => void) | undefined;

	const showRead = (mark: Mark, seq: number) => {
		mark.shown = Math.max(mark.shown ?? seq, seq);
		options.show(mark.organization, mark.conversation, seq);
	};

	const pump = (key: string, mark: Mark) => {
		if (mark.sending || mark.timer !== undefined || mark.wanted === undefined)
			return;
		// A hidden window sends nothing; it goes when the window shows again.
		if (!visibility.visible()) return;
		const due = mark.sentAt + mark.wait - Date.now();
		if (due > 0) {
			mark.timer = setTimeout(() => {
				mark.timer = undefined;
				pump(key, mark);
			}, due);
			return;
		}
		const seq = mark.wanted;
		const waiting = mark.waiting;
		const taken = mark.sent;
		mark.wanted = undefined;
		mark.waiting = [];
		mark.sending = true;
		mark.sent = Math.max(mark.sent, seq);
		mark.sentAt = Date.now();
		void options
			.send(mark.organization, mark.conversation, seq)
			.then((reply) => {
				mark.sending = false;
				// Stopped meanwhile: nothing here is held any more.
				if (marks.get(key) !== mark) {
					for (const resolve of waiting)
						resolve(reply === undefined ? UNREACHED : outcomeOf(reply));
					return;
				}
				if (reply === undefined) {
					// Not reached: the newest place goes again, later each time.
					mark.wanted = Math.max(mark.wanted ?? seq, seq);
					mark.waiting = [...waiting, ...mark.waiting];
					mark.sent = taken;
					mark.wait = Math.min(mark.wait * 2, options.maxRetryMs);
				} else {
					mark.wait = intervalMs;
					if ("refused" in reply) {
						mark.sent = taken;
						mark.shown = undefined;
						options.refused(mark.organization);
					}
					for (const resolve of waiting) resolve(outcomeOf(reply));
				}
				pump(key, mark);
			});
	};

	const markOf = (key: string, organization: OrganizationId, conversation: ConversationId): Mark => {
		let mark = marks.get(key);
		if (!mark) {
			mark = {
				organization,
				conversation,
				waiting: [],
				sent: 0,
				sending: false,
				// The first mark goes at once; the next one interval after it.
				sentAt: Number.NEGATIVE_INFINITY,
				wait: intervalMs,
			};
			marks.set(key, mark);
		}
		return mark;
	};

	const onVisibility = () => {
		if (!visibility.visible()) return;
		for (const [key, mark] of marks) {
			if (mark.wanted === undefined) continue;
			showRead(mark, mark.wanted);
			pump(key, mark);
		}
	};

	return {
		start() {
			unsubscribe ??= visibility.onChange(onVisibility);
		},
		/** Forgets every mark. A mark already on its way still settles; one
		 * not yet sent is given up, as a host not reached. */
		stop() {
			unsubscribe?.();
			unsubscribe = undefined;
			for (const mark of marks.values()) {
				if (mark.timer !== undefined) clearTimeout(mark.timer);
				for (const resolve of mark.waiting) resolve(UNREACHED);
			}
			marks.clear();
		},
		/** The person read the conversation up to `seq`. Settles with the
		 * outcome of the mark that carries it, or a newer place. */
		mark(
			organization: OrganizationId,
			conversation: ConversationId,
			seq: number,
		): Promise<TeamOutcome> {
			const key = `${organization}\u0000${conversation}`;
			const mark = markOf(key, organization, conversation);
			if (seq <= mark.sent && mark.wanted === undefined)
				return Promise.resolve({ taken: true });
			const held = mark;
			held.wanted = Math.max(held.wanted ?? seq, seq);
			if (visibility.visible()) showRead(held, seq);
			const outcome = new Promise<TeamOutcome>((resolve) =>
				held.waiting.push(resolve),
			);
			pump(key, held);
			return outcome;
		},
		/** The person read the conversation up to `seq` somewhere else, which
		 * tells the host: shown read here as a place read here is. */
		heard(organization: OrganizationId, conversation: ConversationId, seq: number): void {
			const mark = markOf(`${organization}\u0000${conversation}`, organization, conversation);
			mark.shown = Math.max(mark.shown ?? seq, seq);
		},
		/** The places shown read here in an organization, to keep over an
		 * answer that has not caught up with them. */
		shown(organization: OrganizationId): [ConversationId, number][] {
			const places: [ConversationId, number][] = [];
			for (const mark of marks.values()) {
				if (mark.organization === organization && mark.shown !== undefined) {
					places.push([mark.conversation, mark.shown]);
				}
			}
			return places;
		},
	};
}

function outcomeOf(reply: TeamReply | TeamRefused): TeamOutcome {
	return "refused" in reply
		? { taken: false, notice: reply.refused }
		: { taken: true };
}
