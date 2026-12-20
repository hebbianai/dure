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
import type { ConversationId, PrincipalId, TeamAnswers, TeamAttachment, TeamNotice } from "@/lib/team/teamModel";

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
/** Why a post goes out by itself no more that the host did not refuse: it was
 * not confirmed while it was new, */
export const NOT_CONFIRMED: TeamNotice = { reason: "not_confirmed" };
/** or a file of it is gone. */
const FILE_GONE: TeamNotice = { reason: "unknown_attachment" };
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
	/** Why it did not go out, and does not by itself any more: the host was
	 * asked and does not have it, or would not say, or it refused it. Its words
	 * wait here for the person. */
	notSent?: TeamNotice;
	/** One of its files can't be read here any more: it may be there whole, so
	 * it is looked for, and never goes out without that file. */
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
			else if (heldAs(post.clientId)) kept.put({ ...post, notSent: reply.refused });
			return reply;
		} finally {
			sending.delete(post.clientId);
		}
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
		kept.put({ ...post, notSent: post.incomplete ? FILE_GONE : NOT_CONFIRMED });
		return true;
	};

	/** Sends `asked` because the person says so. It may arrive without an
	 * answer, so from here on it is looked for like any other. One that lost a
	 * file is only looked for: `null` when it is there. */
	const sendAgain = async (asked: KeptPost): Promise<TeamReply | TeamRefused | null> => {
		if (!asked.incomplete) {
			const { notSent: _notSent, ...post } = asked;
			kept.put(post);
			return send(post, true);
		}
		await settleOne(asked);
		const post = heldAs(asked.clientId);
		if (!post) return null;
		return post.notSent ? { refused: post.notSent } : NOT_SENT;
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
		/** Those that did not go out wait for the person one by one. */
		async tryAllAgain(except: readonly ConversationId[]): Promise<TeamAgain> {
			const posts = inOrder().filter((post) => !post.notSent && !except.includes(post.conversation));
			const refused: { message: string; notice: TeamRefused["refused"] }[] = [];
			let answered = 0;
			let unsent = posts.length;
			for (const { clientId } of posts) {
				// The person may have taken it back while one before it went out.
				const post = heldAs(clientId);
				const reply = post && (await sendAgain(post));
				if (reply === NOT_SENT) break;
				unsent -= 1;
				if (!reply) continue;
				if ("refused" in reply) refused.push({ message: clientId, notice: reply.refused });
				else answered += 1;
			}
			return { answered, refused, unsent };
		},
		/** The person took the words of a post that did not go out, or needs them
		 * no more. One that may have arrived stays: written again, it would stand
		 * twice. */
		letGo(message: string) {
			if (heldAs(message)?.notSent) kept.drop(message);
		},
	};
}
