// Who is in each conversation, as the store reads it: a page at a time, as
// many as the person asked for, and as one list when it is read again.
import type { TeamAnswer, TeamRefused } from "@/lib/team/client/contract";
import type { AskHost } from "@/lib/team/client/reads";
import type { ConversationId, OrganizationId, PrincipalId, TeamOutcome } from "@/lib/team/teamModel";

/** How many members one read asks for: the most a host lists on a page
 * (`MAX_PAGE_ITEMS`). Past them the view offers the next page. */
export const MEMBERS_PAGE = 50;
/** How many pages that list nobody are read past for one that does: a host
 * leaves out who can no longer read the conversation. */
const EMPTY_PAGES = 20;

/** Show more pressed: its outcome, and what ends it. */
interface Press {
	outcome: Promise<TeamOutcome>;
	end: (outcome: TeamOutcome) => void;
}

interface Listing {
	/** How many pages of a conversation's members the view lists. */
	pages: Map<ConversationId, number>;
	/** A page more of them the person waits for: until it is answered, or a
	 * read from the start brought it. */
	presses: Map<ConversationId, Press>;
}

/** `end` says where the members listed go on from, while the host has more. */
export function createMemberReads(
	askHost: AskHost,
	end: (organization: OrganizationId, conversation: ConversationId) => PrincipalId | undefined,
) {
	const listings = new Map<OrganizationId, Listing>();
	const listingOf = (organization: OrganizationId) => {
		let listing = listings.get(organization);
		if (!listing) {
			listing = { pages: new Map(), presses: new Map() };
			listings.set(organization, listing);
		}
		return listing;
	};

	/** The page of members that goes on after `after`, or the first one,
	 * past any that lists nobody. */
	const askPage = async (organization: OrganizationId, conversation: ConversationId, after?: PrincipalId) => {
		const asked = { read: "channel_members", conversation, ...(after === undefined ? {} : { after }) } as const;
		const first = await askHost(organization, { ...asked, limit: MEMBERS_PAGE }, asked);
		let { answer } = first;
		let from = after;
		for (let empty = 0; empty < EMPTY_PAGES; empty += 1) {
			if ("refused" in answer || answer.answer !== "channel_members") break;
			const { members, next } = answer;
			if (members.length > 0 || next === undefined || next === from) break;
			from = next;
			({ answer } = await askHost(organization, { ...asked, after: from, limit: MEMBERS_PAGE }, asked));
		}
		return { answer, take: first.take };
	};

	/** How many pages a read from the start brings: those listed, and one
	 * more while the person waits for it. */
	const wanted = ({ pages, presses }: Listing, conversation: ConversationId) =>
		(pages.get(conversation) ?? 1) + (presses.has(conversation) ? 1 : 0);

	/** The page that goes on after `after`, put under those listed and ending
	 * `press`, unless a read from the start did both. */
	const readNext = async (
		organization: OrganizationId,
		conversation: ConversationId,
		after: PrincipalId,
		press: Press,
	) => {
		const { answer, take } = await askPage(organization, conversation, after);
		const { pages, presses } = listingOf(organization);
		if (presses.get(conversation) !== press) return press.end({ taken: true });
		presses.delete(conversation);
		take(answer);
		if ("refused" in answer) return press.end({ taken: false, notice: answer.refused });
		pages.set(conversation, (pages.get(conversation) ?? 1) + 1);
		press.end({ taken: true });
	};

	return {
		/** A conversation's members from the start: every page the view lists,
		 * taken as one list once all are read, so it never shrinks meanwhile
		 * and a page refused leaves it as it was. */
		async read(organization: OrganizationId, conversation: ConversationId): Promise<TeamAnswer | TeamRefused> {
			const members: PrincipalId[] = [];
			let take: ((answer: TeamAnswer | TeamRefused) => void) | undefined;
			let after: PrincipalId | undefined;
			for (let page = 1; ; page += 1) {
				const asked = await askPage(organization, conversation, after);
				const { answer } = asked;
				take ??= asked.take;
				if ("refused" in answer || answer.answer !== "channel_members") {
					take(answer);
					return answer;
				}
				members.push(...answer.members);
				const listing = listingOf(organization);
				// Asked each time: the person may show more while these are read.
				if (answer.next === undefined || answer.next === after || page >= wanted(listing, conversation)) {
					listing.pages.set(conversation, page);
					// With the page waited for among them.
					const press = listing.presses.get(conversation);
					listing.presses.delete(conversation);
					press?.end({ taken: true });
					const whole = { ...answer, members };
					take(whole);
					return whole;
				}
				after = answer.next;
			}
		},
		/** Lists a page more, and keeps it listed when they are read again.
		 * Pressed again for the page under way, it waits for that one. */
		showMore(organization: OrganizationId, conversation: ConversationId): Promise<TeamOutcome> {
			const after = end(organization, conversation);
			if (after === undefined) return Promise.resolve({ taken: true });
			const { presses } = listingOf(organization);
			const waited = presses.get(conversation);
			if (waited) return waited.outcome;
			let ended: Press["end"] = () => {};
			const outcome = new Promise<TeamOutcome>((resolve) => {
				ended = resolve;
			});
			const press = { outcome, end: ended };
			presses.set(conversation, press);
			void readNext(organization, conversation, after, press);
			return outcome;
		},
		forget: (organization: OrganizationId) => listings.delete(organization),
	};
}
