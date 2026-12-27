// The workspace as Work reads it (#2825, #4424). When an indexed DM can
// sit outside the recent pages, list the actual rows Work has read.
// Local permissions and all other local calls still go to the local client.
//
// A window may ask a server three things: the person's conversations with its
// agents, the messages of one, and the messages that hold some words. It may send their words, their files, what
// they chose or filled in for a question, and how far they read
// (`hub_personal`). The view asks more than that of a
// workspace: its list of conversations and what the person may do there.
// Asked of a server those never leave this app, so a conversation there was
// never listed and its view read without an end. They are answered here
// from what a server is asked and sent.
import type { TeamAnswer, TeamRefused, TeamWatched } from "@/lib/team/client/contract";
import type { TeamRecentPlace } from "@/lib/team/client/recentContract";
import type { TeamClient } from "@/lib/team/client/teamClient";
import type { OrganizationId, PrincipalId, TeamRecentConversation } from "@/lib/team/teamModel";

/** The most conversations one request asks a server for. */
const PAGE = 50;

const UNREADABLE: TeamRefused = { refused: { reason: "unreadable" } };
/** What `hub_personal` says of a request a server is not asked. */
const NOT_ASKED: TeamRefused = { refused: { reason: "not_allowed" } };

interface ServerWorkspaceFacts {
	/** Who the person is there. */
	person: PrincipalId;
	/** How many of its conversations the list holds: the view lists as many,
	 * so each one the person can pick is in it. */
	held(): number;
	indexed?: { organization: OrganizationId; rows(): readonly TeamRecentConversation[] };
	local?: boolean;
	/** It keeps files. */
	files(): boolean;
}

type Listed = Extract<TeamAnswer, { answer: "conversations" }>["items"][number];

/** A conversation of two as the view lists it. */
const listed = (row: TeamRecentConversation, person: PrincipalId): Listed => {
	const other = row.with[0]?.principal;
	return {
		conversation: {
			id: row.conversation,
			kind: row.kind,
			visibility: "private",
			...(other === undefined ? {} : { parties: [person, other] as const }),
			lastSeq: row.newest.seq,
		},
		lastReadSeq: row.lastReadSeq,
		unread: row.unread,
		mentions: 0,
	};
};

/** `client` of a server's workspace, answering what the view asks beyond what
 * a server is asked, and `relist`: the list holds more conversations than
 * before, so the view lists them again. */
export function serverWorkspaceClient(
	client: TeamClient,
	{ person, held, files, indexed, local }: ServerWorkspaceFacts,
): { client: TeamClient; relist(): void } {
	const watching = new Set<(watched: TeamWatched) => unknown>();
	/** The newest conversations, as many as the list holds. */
	const conversations = async (organization: OrganizationId): Promise<TeamAnswer | TeamRefused> => {
		const items: Listed[] = [];
		const most = Math.max(PAGE, held());
		let after: TeamRecentPlace | undefined;
		while (items.length < most) {
			const answer = await client.query(organization, {
				read: "recent",
				kinds: ["dm"],
				...(after ? { after } : {}),
				limit: PAGE,
			});
			if ("refused" in answer) return answer;
			if (answer.answer !== "recent") return UNREADABLE;
			items.push(...answer.items.map((row) => listed(row, person)));
			// A server that does not go on gives no more.
			if (!answer.next || answer.items.length === 0) break;
			after = answer.next;
		}
		return { answer: "conversations", items };
	};
	return {
		client: {
			...client,
			query: async (organization, query) => {
				if (query.read === "conversations" && indexed?.organization === organization) {
					return { answer: "conversations", items: indexed.rows().map((row) => listed(row, person)) };
				}
				if (local) return client.query(organization, query);
				switch (query.read) {
					case "conversations":
						return conversations(organization);
					case "granted":
						// What this app sends a server: the person's words and
						// files in a conversation of theirs. Nothing of the
						// workspace itself.
						return {
							answer: "granted",
							actions:
								query.resource.kind === "conversation" ? ["message.post", ...(files() ? ["file.upload"] : [])] : [],
						};
					// What a server is asked, and who is in, which is not asked of it.
					case "recent":
					case "timeline":
					case "search":
					case "people":
						return client.query(organization, query);
					default:
						return NOT_ASKED;
				}
			},
			hello: local ? client.hello : async () => NOT_ASKED,
			watch: (organization, onWatched) => {
				watching.add(onWatched);
				const stop = client.watch(organization, onWatched);
				return () => {
					watching.delete(onWatched);
					stop();
				};
			},
		},
		relist() {
			// A gap: whoever watches reads again what it shows, its list first.
			for (const onWatched of watching) void onWatched({ gap: true, events: [] });
		},
	};
}
