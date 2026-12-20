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
import type { ConversationId, PrincipalId, TeamAnswers } from "@/lib/team/teamModel";

/** How long a post may go out by itself after it was written. */
export const RESEND_WITHIN_MS = 10 * 60_000;
/** The most messages one lookup page asks for. */
const PAGE = 50;

const NOT_SENT: TeamRefused = { refused: { reason: "not_sent" } };
/** What a request comes to when no answer can be read for it: whether a post
 * arrived is then not known. */
const NO_ANSWER: ReadonlySet<string> = new Set(["unavailable", "unreadable"]);

type Post = Extract<TeamCommand, { do: "post" }>;
/** What a kept post goes out again with. */
type KeptField = "do" | "conversation" | "body" | "mentions" | "clientId" | "answers";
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
	/** The newest message this app had read there when it was written: it can
	 * only stand after that. */
	after: number;
	/** When the person wrote it, by this computer's clock. */
	atMs: number;
	/** The host was asked and does not have it, and it goes out by itself no
	 * more: it is too old, or the host refused it. */
	notSent?: true;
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

const postOf = ({ conversation, clientId, body, mentions, answers }: KeptPost): PlainPost => ({
	do: "post",
	conversation,
	body,
	mentions: mentions ?? [],
	clientId,
	...(answers ? { answers } : {}),
});

const unanswered = (reply: TeamReply | TeamRefused): boolean =>
	"refused" in reply && NO_ANSWER.has(reply.refused.reason);

/** Sends posts to `host` and settles those that got no answer. */
export function createPostSettling(kept: KeptPosts, host: Host, person: PrincipalId) {
	/** The newest message read of each conversation. */
	const newest = new Map<ConversationId, number>();
	/** Those on their way now, from here. */
	const sending = new Set<string>();
	let settling: Promise<boolean> | undefined;

	const inOrder = () => [...kept.list()].sort((a, b) => a.atMs - b.atMs);

	/** Sends `post` and lets go of it once the host answered. */
	const send = async (post: KeptPost): Promise<TeamReply | TeamRefused> => {
		sending.add(post.clientId);
		try {
			const reply = await host.post(postOf(post));
			if (unanswered(reply)) return NOT_SENT;
			kept.drop(post.clientId);
			return reply;
		} finally {
			sending.delete(post.clientId);
		}
	};

	/** Whether the host has `post`; nothing while it can't say. */
	const arrived = async (post: KeptPost): Promise<boolean | undefined> => {
		let after = post.after;
		for (;;) {
			const answer = await host.query({
				read: "timeline",
				conversation: post.conversation,
				range: { after },
				limit: PAGE,
			});
			if ("refused" in answer || answer.answer !== "messages") return undefined;
			if (answer.messages.some((each) => each.author === person && each.clientId === post.clientId)) return true;
			if (!answer.more) return false;
			const last = answer.messages.reduce((seq, each) => Math.max(seq, each.seq), after);
			// A host that does not go on can't say.
			if (last === after) return undefined;
			after = last;
		}
	};

	const settleOne = async (post: KeptPost): Promise<boolean> => {
		const there = await arrived(post);
		if (there === undefined) return false;
		if (there) {
			kept.drop(post.clientId);
			return true;
		}
		const age = Date.now() - post.atMs;
		// One from a later time than now was written by a clock that was wrong.
		if (age >= 0 && age < RESEND_WITHIN_MS) {
			const reply = await send(post);
			if (reply === NOT_SENT) return false;
			if (!("refused" in reply)) return true;
		}
		// Nobody is at the composer it came from: its words stay here.
		kept.put({ ...post, notSent: true });
		return true;
	};

	const open = () => inOrder().filter((post) => !post.notSent && !sending.has(post.clientId));

	return {
		/** What was read of a conversation. */
		read({ messages }: Pick<TeamMessagePage, "messages">) {
			for (const { conversation, seq } of messages)
				newest.set(conversation, Math.max(newest.get(conversation) ?? 0, seq));
		},
		async post({ conversation, clientId, body, mentions, answers }: PlainPost): Promise<TeamReply | TeamRefused> {
			const post: KeptPost = {
				conversation,
				clientId,
				body,
				...(mentions.length ? { mentions } : {}),
				...(answers ? { answers } : {}),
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
			inOrder().map(({ conversation, clientId, body, mentions, answers, notSent }) => ({
				conversation,
				change: "post",
				message: clientId,
				body,
				...(mentions ? { mentions } : {}),
				...(answers ? { answers } : {}),
				...(notSent ? { notSent } : {}),
			})),
		async tryAgain(message: string): Promise<TeamReply | TeamRefused | null> {
			const post = kept.list().find((each) => each.clientId === message);
			return post ? send(post) : null;
		},
		async tryAllAgain(except: readonly ConversationId[]): Promise<TeamAgain> {
			const posts = inOrder().filter((post) => !except.includes(post.conversation));
			const refused: { message: string; notice: TeamRefused["refused"] }[] = [];
			let answered = 0;
			for (const post of posts) {
				const reply = await send(post);
				if (reply === NOT_SENT) break;
				if ("refused" in reply) refused.push({ message: post.clientId, notice: reply.refused });
				else answered += 1;
			}
			return { answered, refused, unsent: posts.length - answered - refused.length };
		},
	};
}
