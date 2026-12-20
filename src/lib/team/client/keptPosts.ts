// The person's posts a personal workspace's host has not answered (#2825). A
// connection that breaks after a post left says nothing of whether it
// arrived, so the post is kept until the host was asked. Nothing old goes out
// by itself: a post the host does not have is sent again only while it is
// new, and waits for the person's word after that.
import type {
	TeamAgain,
	TeamAnswer,
	TeamCommand,
	TeamMessagePage,
	TeamQuery,
	TeamRefused,
	TeamReply,
	TeamUnsentChange,
} from "@/lib/team/client/contract";
import type { ConversationId, PrincipalId, TeamAnswers, TeamAttachment } from "@/lib/team/teamModel";

/** How long a post may go out by itself after it was written. */
export const RESEND_WITHIN_MS = 10 * 60_000;
/** The most messages one lookup page asks for, and the most pages: a host may
 * go on naming messages for as long as it is asked. */
const PAGE = 50;
const MOST_PAGES = 20;
/** How often a host that is there may not say whether it has a post. */
const MOST_UNSAID = 10;
/** The most conversations whose newest message is remembered. */
const MOST_REMEMBERED = 1_000;

const NOT_SENT: TeamRefused = { refused: { reason: "not_sent" } };
/** What a request comes to when no answer can be read for it: whether a post
 * arrived is then not known. */
const NO_ANSWER: ReadonlySet<string> = new Set(["unavailable", "unreadable", "host_error"]);
/** Whether a host that was reached may say more later: it is busy, or can't
 * read what it keeps now. */
const mayYetSay = ({ refused: { reason } }: TeamRefused): boolean =>
	NO_ANSWER.has(reason) || reason === "busy" || reason.startsWith("hosting.");

type Post = Extract<TeamCommand, { do: "post" }>;
/** What a kept post goes out again with. */
type KeptField = "do" | "conversation" | "body" | "mentions" | "clientId" | "answers" | "attachments";
/** A post that is kept whole: one that says more goes out as it is, and stays
 * with whoever wrote it. */
export type PlainPost = Pick<Post, KeptField>;

/** What a post may say beyond that. Each is named, so a field it gains does
 * not go missing when the post goes out again. */
const MORE: Readonly<Record<Exclude<keyof Post, KeptField>, true>> = { thread: true, target: true };

export const isPlainPost = (command: TeamCommand): command is PlainPost & Post =>
	command.do === "post" &&
	Object.keys(MORE).every((field) => (command as unknown as Record<string, unknown>)[field] === undefined);

/** A post without an answer. */
export interface KeptPost {
	conversation: ConversationId;
	clientId: string;
	body: string;
	mentions?: readonly PrincipalId[];
	/** The message it answers, and what was chosen there: such a post can be
	 * without words. */
	answers?: TeamAnswers;
	/** The files it carries, which the host has already. One that no post took
	 * goes there after a while, and the post is refused then. */
	attachments?: readonly TeamAttachment[];
	/** The newest message this app had read there when it was written: it can
	 * only stand after that. */
	after: number;
	/** When the person wrote it, by this computer's clock. */
	atMs: number;
	/** The host was asked and does not have it, or would not say, and it goes
	 * out by itself no more: it is too old, or the host refused it. Sent again
	 * it keeps its client id, so one the host has after all stands once. */
	notSent?: true;
	/** One of its files can't be read here any more: it may be there whole, and
	 * goes out without that file only when the person says so. */
	incomplete?: true;
}

/** Where one workspace's posts are kept: beyond a restart of the app. */
export interface KeptPosts {
	list(): readonly KeptPost[];
	/** Keeps `post`, in place of one with the same client id. */
	put(post: KeptPost): void;
	drop(clientId: string): void;
}

interface Host {
	query(query: TeamQuery): Promise<TeamAnswer | TeamRefused>;
	post(post: PlainPost): Promise<TeamReply | TeamRefused>;
}

const postOf = ({ conversation, clientId, body, mentions, answers, attachments }: KeptPost): PlainPost => ({
	do: "post",
	conversation,
	body,
	mentions: mentions ?? [],
	clientId,
	...(answers ? { answers } : {}),
	...(attachments ? { attachments } : {}),
});

const unanswered = (reply: TeamReply | TeamRefused): boolean =>
	"refused" in reply && NO_ANSWER.has(reply.refused.reason);

/** Sends posts to `host` and settles those that got no answer. */
export function createPostSettling(kept: KeptPosts, host: Host, person: PrincipalId) {
	/** The newest message read of each conversation. */
	const newest = new Map<ConversationId, number>();
	/** Those on their way now, from here. */
	const sending = new Set<string>();
	/** How often the host did not say whether it has a post. */
	const unsaid = new Map<string, number>();
	let settling: Promise<boolean> | undefined;

	const inOrder = () => [...kept.list()].sort((a, b) => a.atMs - b.atMs);
	const heldAs = (clientId: string) => kept.list().find((each) => each.clientId === clientId);

	/** Sends `post` and lets go of it once the host answered. `alone`: its
	 * words are in no composer any more, so those of one that is refused stay
	 * here, unless the person took them back meanwhile. */
	const send = async (post: KeptPost, alone = false): Promise<TeamReply | TeamRefused> => {
		sending.add(post.clientId);
		try {
			const reply = await host.post(postOf(post));
			if (unanswered(reply)) {
				// It may have arrived, whatever another window said of it meanwhile.
				if (heldAs(post.clientId)?.notSent) kept.put(post);
				return NOT_SENT;
			}
			if (!alone || !("refused" in reply)) kept.drop(post.clientId);
			else if (heldAs(post.clientId)) kept.put({ ...post, notSent: true });
			return reply;
		} finally {
			sending.delete(post.clientId);
		}
	};

	/** Sends `post` because the person says so. It may arrive without an
	 * answer, so from here on it is looked for like any other. */
	const sendAgain = ({ notSent: _notSent, incomplete: _incomplete, ...post }: KeptPost) => {
		kept.put(post);
		return send(post, true);
	};

	/** Whether the host has `post`: `later` while it may yet say, `untold`
	 * when it will not. */
	const lookUp = async (post: KeptPost): Promise<"there" | "missing" | "later" | "untold"> => {
		let after = post.after;
		for (let page = 0; page < MOST_PAGES; page += 1) {
			const answer = await host.query({
				read: "timeline",
				conversation: post.conversation,
				range: { after },
				limit: PAGE,
			});
			if ("refused" in answer) {
				// Out of reach from the start, it was not asked at all.
				if (answer.refused.reason === "unavailable" && page === 0) return "later";
				const times = (unsaid.get(post.clientId) ?? 0) + 1;
				unsaid.set(post.clientId, times);
				return mayYetSay(answer) && times < MOST_UNSAID ? "later" : "untold";
			}
			if (answer.answer !== "messages") return "untold";
			if (answer.messages.some((each) => each.author === person && each.clientId === post.clientId)) return "there";
			if (!answer.more) return "missing";
			const last = answer.messages.reduce((seq, each) => Math.max(seq, each.seq), after);
			if (last === after) break;
			after = last;
		}
		return "untold";
	};

	const open = () => inOrder().filter((post) => !post.notSent && !sending.has(post.clientId));

	const settleOne = async (asked: KeptPost): Promise<boolean> => {
		const found = await lookUp(asked);
		if (found === "later") return false;
		unsaid.delete(asked.clientId);
		// Meanwhile the person may have taken it back, or sent it themselves.
		const post = open().find((each) => each.clientId === asked.clientId);
		if (!post) return false;
		if (found === "there") {
			kept.drop(post.clientId);
			return true;
		}
		const age = Date.now() - post.atMs;
		// One from a later time than now was written by a clock that was wrong.
		const isNew = age >= 0 && age < RESEND_WITHIN_MS;
		if (found === "missing" && isNew && !post.incomplete) return (await send(post, true)) !== NOT_SENT;
		kept.put({ ...post, notSent: true });
		return true;
	};

	return {
		/** What was read of a conversation. */
		read({ messages }: Pick<TeamMessagePage, "messages">) {
			for (const { conversation, seq } of messages) {
				const known = newest.get(conversation) ?? 0;
				// The one read last is the last to be forgotten.
				newest.delete(conversation);
				newest.set(conversation, Math.max(known, seq));
			}
			for (const conversation of newest.keys()) {
				if (newest.size <= MOST_REMEMBERED) break;
				newest.delete(conversation);
			}
		},
		async post(written: PlainPost): Promise<TeamReply | TeamRefused> {
			const { conversation, clientId, body, mentions, answers, attachments } = written;
			const post: KeptPost = {
				conversation,
				clientId,
				body,
				...(mentions.length ? { mentions } : {}),
				...(answers ? { answers } : {}),
				...(attachments?.length ? { attachments } : {}),
				after: newest.get(conversation) ?? 0,
				atMs: Date.now(),
			};
			kept.put(post);
			return send(post);
		},
		/** The host was reached: asks it for each post without an answer. Says
		 * whether something became of one. */
		settle(): Promise<boolean> {
			settling ??= (async () => {
				let settled = false;
				for (const post of open()) settled = (await settleOne(post)) || settled;
				return settled;
			})().finally(() => {
				settling = undefined;
			});
			return settling;
		},
		waits: () => open().length > 0,
		unsent: (): readonly TeamUnsentChange[] =>
			inOrder().map(({ conversation, clientId, body, mentions, answers, attachments, notSent }) => ({
				conversation,
				change: "post",
				message: clientId,
				body,
				...(mentions ? { mentions } : {}),
				...(answers ? { answers } : {}),
				...(attachments ? { attachments } : {}),
				...(notSent ? { notSent } : {}),
			})),
		async tryAgain(message: string): Promise<TeamReply | TeamRefused | null> {
			const post = heldAs(message);
			return post ? sendAgain(post) : null;
		},
		async tryAllAgain(except: readonly ConversationId[]): Promise<TeamAgain> {
			const posts = inOrder().filter((post) => !except.includes(post.conversation));
			const refused: { message: string; notice: TeamRefused["refused"] }[] = [];
			let answered = 0;
			let unsent = posts.length;
			for (const { clientId } of posts) {
				// The person may have taken it back while one before it went out.
				const post = heldAs(clientId);
				const reply = post && (await sendAgain(post));
				if (reply === NOT_SENT) break;
				if (reply && "refused" in reply) {
					// Not sent all the same, and kept.
					refused.push({ message: clientId, notice: reply.refused });
					continue;
				}
				unsent -= 1;
				if (reply) answered += 1;
			}
			return { answered, refused, unsent };
		},
	};
}
