// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type { MessageSearch } from "@/lib/team/direct/directConversations";
import { conversationKey, type TeamMessage } from "@/lib/team/teamModel";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { changeRow, noChoices, organizeWorkRows, withGroupFolded } from "@/lib/work/workSections";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { t } from "@/lib/i18n";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const listed = vi.hoisted(() => ({ rows: [] as WorkRow[], every: [] as WorkRow[], sources: [] as object[] }));
const messages = vi.hoisted(() => ({ search: vi.fn(), stop: vi.fn(), searches: true }));
vi.mock("@/lib/team/direct/appDirectConversations", async (original) => ({
	...(await original<typeof import("@/lib/team/direct/appDirectConversations")>()),
	useDirectConversations: () => ({
		sources: listed.sources,
		rows: listed.every.flatMap((each) => (each.direct ? [each.direct] : [])),
	}),
	directConversations: () => ({
		search: messages.search,
		searches: () => messages.searches,
		workspaceOf: (profile: string) => ({ organization: `org-${profile}` }),
	}),
}));
vi.mock("@/components/work/useWorkConversations", async (original) => ({
	...(await original<typeof import("@/components/work/useWorkConversations")>()),
	useWorkConversations: () => {
		const choices = useWorkListChoices.getState();
		const list = { rows: listed.rows, every: listed.every };
		return { choices, ...organizeWorkRows(list, choices, () => ({ id: "p", name: "one" })), every: listed.every, selected: undefined };
	},
}));

import { WorkConversationList } from "@/components/work/WorkConversationList";

const initial = useStore.getState();
/** What the backends answer a search. */
let answers: MessageSearch;
beforeEach(() => {
	vi.useFakeTimers();
	answers = { hits: [], missed: [], more: false, pending: false };
	messages.searches = true;
	listed.sources = [{ profile: "local", state: "ready", notSent: [] }];
	messages.search.mockReset().mockImplementation((_text: string, told: (found: MessageSearch) => void) => {
		told(answers);
		return messages.stop;
	});
});
/** The pause after which the messages are searched. */
const paused = () => act(() => vi.advanceTimersByTime(250));
afterEach(() => {
	cleanup();
	useStore.setState(initial, true);
	useWorkConversationStore.setState({ query: null, all: false });
	useChannelsView.setState({ messageJump: null });
	vi.useRealTimers();
});

/** A row of one of the app's agents, named `name`, in the project `project`;
 * with `said`, its conversation's newest words. */
function row(id: string, name: string, project: string, said?: string): WorkRow {
	return {
		key: `local\n${id}`,
		waits: false,
		agent: {
			id,
			profile: "local",
			managed: false,
			leads: false,
			needsPerson: false,
			session: "live",
			app: agentFixture({ id, name: id, displayName: name, projectId: project }),
		},
		...(said === undefined
			? {}
			: {
					atMs: 1_000,
					direct: {
						key: `local dm-${id}`,
						conversation: `dm-${id}`,
						kind: "dm" as const,
						with: [{ principal: `p-${id}`, kind: "agent" as const, agentId: id, name }],
						newest: { seq: 1, atMs: 1_000, author: `p-${id}`, text: said, files: 0 },
						unread: 0,
						lastReadSeq: 1,
						source: { profile: "local" },
						notSent: false,
					},
				}),
	};
}

function seed() {
	const lead = row("lead", "Release lead", "p-dure", "The login work is split in three.");
	const docs = row("docs", "Docs site", "p-site", "Published.");
	// Managed, and it said nothing: the list leaves it out.
	const worker = row("worker", "QA runner", "p-dure");
	listed.rows = [lead, docs];
	listed.every = [lead, docs, worker];
	useStore.setState({
		projects: [
			{ id: "p-dure", name: "dure", path: "/repo/dure", kind: "local", isRepo: true },
			{ id: "p-site", name: "website", path: "/repo/website", kind: "local", isRepo: true },
		],
		agents: listed.every.flatMap((each) => (each.agent ? [each.agent.app] : [])),
	});
}

const names = () => screen.queryAllByRole("listitem").map((item) => item.textContent ?? "");
const icon = () => screen.getByRole("button", { name: t("work.conversations.search") });
const field = () => screen.getByRole("textbox", { name: t("work.conversations.search") });
const search = (text: string) => fireEvent.change(field(), { target: { value: text } });

describe("search in the Work list (#2651)", () => {
	it("opens from the icon beside the name, with the field ready to type in", () => {
		seed();
		render(<WorkConversationList />);
		expect(screen.queryByRole("textbox")).toBeNull();
		fireEvent.click(icon());
		expect(document.activeElement).toBe(field());
		expect(icon().getAttribute("aria-pressed")).toBe("true");
		// Nothing typed yet: the list is as it was.
		expect(names()).toHaveLength(2);
	});

	it("finds by name, project and, where messages can't be searched, the newest words, also an agent the list leaves out", () => {
		seed();
		messages.searches = false;
		render(<WorkConversationList />);
		fireEvent.click(icon());
		search("qa");
		expect(names()).toEqual([expect.stringContaining("QA runner")]);
		search("DURE");
		expect(names()).toEqual([expect.stringContaining("Release lead"), expect.stringContaining("QA runner")]);
		search("published");
		expect(names()).toEqual([expect.stringContaining("Docs site")]);
	});

	it("finds a row in a group the person folded, with no heading among what is found", () => {
		seed();
		// A section beside the project gives both a heading; the project is folded.
		const sectioned = changeRow(noChoices, listed.rows[1], { operation: "move", section: "Site" });
		useWorkListChoices.setState(withGroupFolded(sectioned, "project:p", true));
		render(<WorkConversationList />);
		expect(names()).toEqual([expect.stringContaining("Docs site")]);
		expect(screen.getByRole("button", { name: /^one/, expanded: false })).toBeTruthy();
		fireEvent.click(icon());
		search("release");
		expect(names()).toEqual([expect.stringContaining("Release lead")]);
		expect(screen.queryByRole("button", { name: /^one/ })).toBeNull();
		useWorkListChoices.setState(noChoices);
	});

	it("says so when nothing matches", () => {
		seed();
		render(<WorkConversationList />);
		fireEvent.click(icon());
		search("no such agent");
		expect(names()).toEqual([]);
		paused();
		expect(screen.getByText(t("work.conversations.noMatches"))).toBeTruthy();
	});

	it("closes on Escape: the list is back, and the icon has the focus", () => {
		seed();
		render(<WorkConversationList />);
		fireEvent.click(icon());
		search("qa");
		fireEvent.keyDown(field(), { key: "Escape" });
		expect(screen.queryByRole("textbox")).toBeNull();
		expect(names()).toHaveLength(2);
		expect(document.activeElement).toBe(icon());
		expect(useWorkConversationStore.getState().query).toBeNull();
	});

	it("opens the one that was found, though the list leaves it out", () => {
		seed();
		render(<WorkConversationList />);
		fireEvent.click(icon());
		search("qa");
		fireEvent.click(screen.getByRole("button", { name: /QA runner/ }));
		expect(useWorkConversationStore.getState().selected).toBe("local\nworker");
	});
});

describe("messages in the Work list's search (#3270)", () => {
	const hit = (profile: string, conversation: string, seq: number, body: string) => ({
		key: `${profile} ${conversation}`,
		message: { conversation, seq, body, createdAtMs: Date.now() } as TeamMessage,
	});
	const found = () => within(screen.getByRole("region", { name: t("work.search.messages") }));
	const open = () => {
		const { rerender } = render(<WorkConversationList />);
		fireEvent.click(icon());
		return () => rerender(<WorkConversationList />);
	};

	it("shows an older reply no row says, and opens its conversation there with the search left as it is", () => {
		seed();
		answers.hits = [hit("local", "dm-docs", 7, "Moved the **redirects** to the edge.")];
		open();
		search("redirects");
		expect(messages.search).not.toHaveBeenCalled();
		paused();
		expect(messages.search).toHaveBeenCalledTimes(1);
		const item = found().getByRole("button");
		expect(item.textContent).toContain("Docs site");
		expect(item.textContent).toContain("Moved the redirects to the edge.");
		expect(within(item).getByText("one")).toBeTruthy();
		expect(item.querySelector("mark")?.textContent).toBe("redirects");
		fireEvent.click(item);
		expect(useWorkConversationStore.getState()).toMatchObject({ selected: "local\ndocs", query: "redirects" });
		expect(useChannelsView.getState().messageJump).toMatchObject({
			conversation: conversationKey("org-local", "dm-docs"),
			seq: 7,
		});
		expect(found().getByRole("button")).toBeTruthy();
	});

	it("says the newest message once, among the messages, and which words are the person's own", () => {
		seed();
		const own = hit("local", "dm-docs", 1, "Published.");
		answers.hits = [{ ...own, message: { ...own.message, shownAs: "local" } }];
		open();
		search("published");
		paused();
		expect(names()).toHaveLength(1);
		expect(found().getByRole("button").textContent).toContain(t("work.conversations.yours", { text: "Published." }));
	});

	it("tells agents of one name apart, by computer and else by id", () => {
		const one = row("one", "Fixer", "p-dure", "a");
		const two = row("two", "Fixer", "p-dure", "b");
		const far = row("far", "Fixer", "p-dure", "c");
		if (far.direct) far.direct = { ...far.direct, key: "ssh-build dm-far", source: { profile: "ssh-build", server: "Build box" } };
		seed();
		listed.rows = listed.every = [one, two, far];
		listed.sources = [
			{ profile: "local", state: "ready", notSent: [] },
			{ profile: "ssh-build", server: "Build box", state: "ready", notSent: [] },
		];
		answers.hits = [
			hit("local", "dm-one", 1, "the pool"),
			hit("local", "dm-two", 1, "the pool"),
			hit("ssh-build", "dm-far", 1, "the pool"),
		];
		open();
		search("pool");
		paused();
		const shown = found()
			.getAllByRole("button")
			.map((item) => item.textContent ?? "");
		expect(new Set(shown).size).toBe(3);
		expect(shown[2]).toContain("Build box");
		expect(shown[0]).toContain(t("common.backend.thisComputer"));
		// Also where only one of them said it.
		answers.hits = [hit("local", "dm-one", 1, "the pool")];
		search("the pool");
		paused();
		expect(found().getByRole("button").textContent).toContain(shown[0].split(" · ").slice(-1)[0]);
	});

	it("says which computers were not searched, and shows nothing of a conversation that is gone", () => {
		seed();
		answers = {
			hits: [hit("local", "dm-of-another-account", 1, "secret plan")],
			missed: [
				{ source: { profile: "ssh-a", server: "Attic" }, why: "unreachable" },
				{ source: { profile: "ssh-b", server: "Barn" }, why: "old" },
				{ source: { profile: "ssh-c", server: "Cellar" }, why: "part" },
			],
			more: false,
			pending: false,
		};
		open();
		search("plan");
		paused();
		expect(screen.queryByText(/secret/)).toBeNull();
		expect(screen.getByText(t("work.search.unreachable", { computer: "Attic" }))).toBeTruthy();
		expect(screen.getByText(t("work.search.old", { computer: "Barn" }))).toBeTruthy();
		expect(screen.getByText(t("work.search.part", { computer: "Cellar" }))).toBeTruthy();
	});

	it("searches again for the same words when an agent says something new or a computer comes back", () => {
		seed();
		listed.sources = [{ profile: "local", state: "waiting", notSent: [] }];
		const again = open();
		search("redirects");
		paused();
		expect(screen.getByText(t("work.conversations.noMatches"))).toBeTruthy();
		listed.sources = [{ profile: "local", state: "ready", notSent: [] }];
		again();
		paused();
		expect(messages.search).toHaveBeenCalledTimes(2);
		answers = { ...answers, hits: [hit("local", "dm-lead", 2, "The redirects are done.")] };
		listed.rows = listed.every = [row("lead", "Release lead", "p-dure", "The redirects are done."), ...listed.every.slice(1)];
		again();
		paused();
		expect(messages.search).toHaveBeenCalledTimes(3);
		expect(found().getByRole("button").textContent).toContain("The redirects are done.");
		// Nothing new: nothing is asked.
		again();
		paused();
		expect(messages.search).toHaveBeenCalledTimes(3);
	});

	it("doesn't say that nothing matches words it has not searched for yet", () => {
		seed();
		open();
		search("zzzq");
		paused();
		expect(screen.getByText(t("work.conversations.noMatches"))).toBeTruthy();
		search("redirects");
		expect(screen.queryByText(t("work.conversations.noMatches"))).toBeNull();
		expect(screen.getByText(t("work.search.searching"))).toBeTruthy();
	});

	it("searches for pasted words as one line", () => {
		seed();
		open();
		search("  port\t5432 ");
		paused();
		expect(messages.search).toHaveBeenCalledWith("port 5432", expect.any(Function));
	});

	it("stops the search the person typed on from", () => {
		seed();
		open();
		search("red");
		paused();
		search("redirects");
		expect(messages.stop).toHaveBeenCalled();
		paused();
		expect(messages.search.mock.calls.map(([text]) => text)).toEqual(["red", "redirects"]);
	});
});
