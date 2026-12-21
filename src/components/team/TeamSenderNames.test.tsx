// @vitest-environment jsdom

import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamMessageRow } from "@/components/team/TeamMessageRow";
import { TeamMilestoneRow } from "@/components/team/TeamMilestoneRow";
import { TeamName } from "@/components/team/TeamName";
import { t } from "@/lib/i18n";
import {
	conversationKey,
	peopleRead,
	unnamedAuthor,
	type TeamChannelsActions,
	type TeamChannelsSnapshot,
	type TeamMessage,
	type TeamMilestone,
	type TeamPrincipal,
} from "@/lib/team/teamModel";

const MINA: TeamPrincipal = { kind: "person", id: "prn-mina", name: "Mina", handle: "mina" };
const STORY: TeamPrincipal = {
	kind: "agent",
	id: "prn-story",
	name: "dure-story",
	handle: "dure-story",
	owner: "prn-mina",
	provider: "claude",
};
const C = conversationKey("o", "c");

/** What the view holds: `people` as they were read, none while they were
 * not read yet. */
function snapshot(people: readonly TeamPrincipal[], personal = false): TeamChannelsSnapshot {
	return {
		viewer: MINA.id,
		organizations: [{ id: "o", name: "Mina", personal, granted: [] }],
		organizationMembers: new Map([["o", people.map((each) => each.id)]]),
		directory: new Map(people.map((each) => [each.id, each])),
		conversations: new Map([
			[
				"o",
				[
					{
						key: C,
						conversation: { id: "c", kind: "dm", visibility: "private", lastSeq: 1 },
						lastReadSeq: 1,
						unread: 0,
						mentions: 0,
						granted: [],
					},
				],
			],
		]),
		members: new Map(),
		messages: new Map(),
		milestones: new Map(),
	};
}

/** An agent's first words to the person, sent with `dure notify` and files. */
const notified: TeamMessage = {
	id: "c:1",
	conversation: "c",
	seq: 1,
	author: STORY.id,
	body: "The new homepage video is ready.",
	mentions: [],
	clientId: "x",
	createdAtMs: 0,
	replies: 0,
	shownAs: "agent",
	attachments: [
		{ id: "att-1", name: "desktop.png", mediaType: "image/png", bytes: 10, sha256: "a".repeat(64) },
		{ id: "att-2", name: "phone.mp4", mediaType: "video/mp4", bytes: 10, sha256: "b".repeat(64) },
	],
};

const within = (people: readonly TeamPrincipal[], children: React.ReactNode, personal = false) => (
	<TeamChannelsProvider source={{ snapshot: snapshot(people, personal), actions: {} as TeamChannelsActions }}>
		{children}
	</TeamChannelsProvider>
);
const row = (message: TeamMessage) => (
	<TeamMessageRow conversation={C} message={message} grouped={false} granted={[]} inThread={false} onOpenThread={vi.fn()} />
);
const bars = () => document.querySelectorAll("[data-slot='team-name-unknown']").length;
const blanks = () => document.querySelectorAll("[data-slot='team-avatar-unknown']").length;
const plainMark = () => document.querySelector("[data-slot='team-avatar-unnamed'] svg");
/** What the message's head reads: the sender, before the time. */
const head = () => document.querySelector("[data-slot='team-message'] time")?.parentElement?.textContent ?? "";

beforeEach(() => {
	vi.useFakeTimers();
	// A picture is read once it is in view; none is here.
	vi.stubGlobal(
		"IntersectionObserver",
		class {
			observe() {}
			disconnect() {}
		},
	);
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
	vi.unstubAllGlobals();
});

describe("peopleRead", () => {
	it("is whether the people name the viewer, which they always do once read", () => {
		expect(peopleRead(snapshot([]))).toBe(false);
		// A party named by its conversation is not the people.
		expect(peopleRead(snapshot([STORY]))).toBe(false);
		expect(peopleRead(snapshot([MINA]))).toBe(true);
	});
});

describe("unnamedAuthor", () => {
	const by = (author: string, shownAs?: TeamMessage["shownAs"]) => ({ author, ...(shownAs ? { shownAs } : {}) });

	it("is the viewer for their own message, wherever it is", () => {
		expect(unnamedAuthor(by(MINA.id, "local"), MINA.id, { personal: true })).toBe("you");
		expect(unnamedAuthor(by(MINA.id, "signed"), MINA.id, undefined)).toBe("you");
	});

	it("is an agent where the host vouches for its message, or in the person's own workspace", () => {
		expect(unnamedAuthor(by(STORY.id, "agent"), MINA.id, undefined)).toBe("agent");
		// Only agents write there besides the person, whatever checked the message.
		expect(unnamedAuthor(by(STORY.id), MINA.id, { personal: true })).toBe("agent");
		expect(unnamedAuthor(by(STORY.id, "signed"), MINA.id, { personal: true })).toBe("agent");
	});

	it("is someone otherwise", () => {
		expect(unnamedAuthor(by("prn-ray", "signed"), MINA.id, { personal: false })).toBe("someone");
		expect(unnamedAuthor(by("prn-ray"), MINA.id, undefined)).toBe("someone");
	});
});

describe("who wrote a message, when nobody names them", () => {
	it("names an agent's first message with files by its name and mark, once it is known", () => {
		render(within([MINA, STORY], row(notified)));
		expect(head()).toContain("dure-story");
		expect(bars() + blanks()).toBe(0);
		expect(plainMark()).toBeNull();
	});

	it("reads Agent with a plain mark at once when the people were read without it: no placeholder stays", () => {
		// The people as the window read them before the agent first wrote.
		render(within([MINA], row(notified)));
		expect(head()).toContain(t("team.agent.unnamed"));
		expect(bars() + blanks()).toBe(0);
		expect(plainMark()).not.toBeNull();
		// Never the id, and no letter that reads as an initial.
		expect(document.body.textContent).not.toContain("prn-");
		expect(document.querySelector("[data-slot='team-avatar-unnamed']")?.textContent).toBe("");
	});

	it("holds the place only for a moment while the people are not read, then says who it is", () => {
		const view = render(within([], row(notified)));
		expect(bars()).toBe(1);
		expect(blanks()).toBe(1);
		expect(head()).toContain(t("team.agent.unnamed")); // for a screen reader
		act(() => void vi.advanceTimersByTime(1_999));
		expect(bars()).toBe(1);
		act(() => void vi.advanceTimersByTime(1));
		expect(bars() + blanks()).toBe(0);
		expect(head()).toContain(t("team.agent.unnamed"));
		expect(plainMark()).not.toBeNull();
		// The name, as soon as someone says it.
		view.rerender(within([MINA, STORY], row(notified)));
		expect(head()).toContain("dure-story");
		expect(head()).not.toContain(t("team.agent.unnamed"));
		expect(plainMark()).toBeNull();
	});

	it("reads Someone for a message no host vouches for as an agent's", () => {
		render(within([MINA], row({ ...notified, shownAs: "signed", attachments: undefined })));
		expect(head()).toContain(t("team.someone"));
		expect(head()).not.toContain(t("team.agent.unnamed"));
		expect(plainMark()).not.toBeNull();
	});

	it("reads You on the person's own message while nobody says their name", () => {
		render(within([], row({ ...notified, author: MINA.id, shownAs: "local", attachments: undefined }), true));
		act(() => void vi.advanceTimersByTime(2_000));
		expect(head()).toContain(t("team.personal.you"));
		expect(bars() + blanks()).toBe(0);
	});

	it("names the agent of a milestone the same way", () => {
		const milestone: TeamMilestone = {
			id: "ms-1",
			agent: STORY.id,
			kind: "agent.turn_finished",
			atMs: 0,
			evidence: "observed",
			conversation: "c",
			fields: {},
		};
		render(within([MINA], <TeamMilestoneRow milestone={milestone} />));
		expect(document.querySelector("[data-slot='team-milestone']")?.textContent).toContain(t("team.agent.unnamed"));
		expect(bars()).toBe(0);
	});
});

describe("a name or a mark with nothing to read the people from", () => {
	it("never stays a placeholder either", () => {
		render(
			<>
				<TeamName name={undefined} />
				<TeamAvatar principal={undefined} size={16} />
			</>,
		);
		expect(bars()).toBe(1);
		expect(blanks()).toBe(1);
		act(() => void vi.advanceTimersByTime(2_000));
		expect(bars() + blanks()).toBe(0);
		expect(screen.getByText(t("team.someone"))).toBeTruthy();
		expect(plainMark()).not.toBeNull();
	});

	it("is the name alone when there is one", () => {
		render(<TeamName name="Mina" />);
		expect(document.body.textContent).toBe("Mina");
	});
});
