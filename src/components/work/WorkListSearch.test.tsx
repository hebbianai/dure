// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import type { DirectSearched } from "@/lib/team/direct/directConversations";
import { conversationKey, type TeamMessage } from "@/lib/team/teamModel";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { changeRow, noChoices, organizeWorkRows, withGroupFolded } from "@/lib/work/workSections";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { currentLang, setLang, t } from "@/lib/i18n";
import { formatMoment } from "@/lib/ui/moment";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const listed = vi.hoisted(() => ({ rows: [] as WorkRow[], every: [] as WorkRow[], sources: [] as object[] }));
const messages = vi.hoisted(() => ({ search: vi.fn(), searches: true }));
vi.mock("@/lib/team/direct/appDirectConversations", async (original) => ({
	...(await original<typeof import("@/lib/team/direct/appDirectConversations")>()),
	useDirectConversations: () => ({
		sources: listed.sources,
		rows: listed.every.flatMap((each) => (each.direct ? [each.direct] : [])),
	}),
	directConversations: () => ({
		subscribe: () => () => undefined,
		getState: () => ({ sources: listed.sources }),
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
		const chosen = useWorkConversationStore((state) => state.selected);
		const selected = listed.every.find((each) => each.key === chosen);
		return { choices, ...organizeWorkRows(list, choices, () => ({ id: "p", name: "one" })), every: listed.every, selected };
	},
}));

import { WorkConversationList } from "@/components/work/WorkConversationList";

const initial = useStore.getState();
/** What each backend answers a search; nothing found unless said here. */
let answers: Record<string, DirectSearched>;
beforeEach(() => {
	vi.useFakeTimers();
	answers = {};
	messages.searches = true;
	listed.sources = [{ profile: "local", state: "ready", notSent: [] }];
	messages.search
		.mockReset()
		.mockImplementation(async (profile: string): Promise<DirectSearched> => answers[profile] ?? { hits: [], more: false });
});
/** The pause after which the messages are searched. */
const paused = () => act(() => vi.advanceTimersByTimeAsync(250));
afterEach(() => {
	cleanup();
	useStore.setState(initial, true);
	useWorkConversationStore.setState({ query: null, all: false, columns: [], selected: null, match: null });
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

	it("finds a waiting child by its displayed name before it has a conversation", () => {
		seed();
		const child = { agentId: "review", name: "Patch reviewer", profile: "local", lead: listed.rows[0].key };
		const waiting = { key: "local\nreview", child, waits: true, startWaits: true, atMs: 2_000 };
		listed.rows.unshift(waiting);
		listed.every.unshift(waiting);
		render(<WorkConversationList />);
		expect(screen.getByText(child.name)).toBeTruthy();
		fireEvent.click(icon());
		search("reviewer");
		expect(names()).toEqual([expect.stringContaining(child.name)]);
		fireEvent.click(screen.getByText(child.name));
		expect(useWorkConversationStore.getState().selected).toBe(waiting.key);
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

	it("says so when nothing matches", async () => {
		seed();
		render(<WorkConversationList />);
		fireEvent.click(icon());
		search("no such agent");
		expect(names()).toEqual([]);
		await paused();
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
	const hit = (conversation: string, seq: number, body: string, shownAs?: "local") =>
		({ conversation, seq, body, createdAtMs: Date.now(), shownAs }) as TeamMessage;
	const finds = (...hits: TeamMessage[]): DirectSearched => ({ hits, more: false });
	const found = () => within(screen.getByRole("region", { name: t("work.search.messages") }));
	const open = () => {
		const { rerender } = render(<WorkConversationList />);
		fireEvent.click(icon());
		return () => rerender(<WorkConversationList />);
	};

	it("shows an older reply no row says, and opens its conversation there with the search left as it is", async () => {
		seed();
		answers.local = finds(hit("dm-docs", 7, "Moved the **redirects** to the edge."));
		open();
		search("redirects");
		expect(messages.search).not.toHaveBeenCalled();
		await paused();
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

	it("says the newest message once, among the messages, and which words are the person's own", async () => {
		seed();
		answers.local = finds(hit("dm-docs", 1, "Published.", "local"));
		open();
		search("published");
		await paused();
		expect(names()).toHaveLength(1);
		expect(found().getByRole("button").textContent).toContain(t("work.conversations.yours", { text: "Published." }));
	});

	it("tells agents of one name apart, by computer and else by branch", async () => {
		const one = row("one", "Fixer", "p-dure", "a");
		const two = row("two", "Fixer", "p-dure", "b");
		const far = row("far", "Fixer", "p-dure", "c");
		for (const each of [one, two]) if (each.agent) each.agent.app = { ...each.agent.app, branch: `agent/${each.agent.id}` };
		if (far.direct) far.direct = { ...far.direct, key: "ssh-build dm-far", source: { profile: "ssh-build", server: "Build box" } };
		seed();
		listed.rows = listed.every = [one, two, far];
		listed.sources = [
			{ profile: "local", state: "ready", notSent: [] },
			{ profile: "ssh-build", server: "Build box", state: "ready", notSent: [] },
		];
		answers = {
			local: finds(hit("dm-one", 1, "the pool"), hit("dm-two", 1, "the pool")),
			"ssh-build": finds(hit("dm-far", 1, "the pool")),
		};
		open();
		search("pool");
		await paused();
		const shown = found()
			.getAllByRole("button")
			.map((item) => item.textContent ?? "");
		expect(new Set(shown).size).toBe(3);
		expect(shown[2]).toContain("Build box");
		expect(shown[0]).toContain(" · agent/one");
		expect(shown[1]).toContain(" · agent/two");
		expect(shown.join()).not.toContain("dm-");
		expect(shown[0]).toContain(t("common.backend.thisComputer"));
		// Also where only one of them said it.
		answers = { local: finds(hit("dm-one", 1, "the pool")) };
		search("the pool");
		await paused();
		expect(found().getByRole("button").textContent).toContain(shown[0].split(" · ").slice(-1)[0]);
	});

	it.each([
		["en", "last message Dec 24"],
		["ko", "마지막 메시지 12월 24일"],
	] as const)("dates an unlisted agent by its newest message even when only an older one matches in %s", async (lang, detail) => {
		const previous = currentLang();
		setLang(lang);
		try {
			vi.setSystemTime(new Date(2027, 0, 10));
			const source = { profile: "ssh-studio", server: "Studio" };
			const unlisted = (id: string, day: number): WorkRow => {
				const direct = row(id, "Fixer", "p-dure", "Done.").direct!;
				const atMs = new Date(2026, 11, day, 15, 40).getTime();
				return {
					key: `${source.profile}\n${id}`,
					waits: false,
					atMs,
					direct: {
						...direct, source, key: `${source.profile} ${direct.conversation}`,
						newest: { ...direct.newest, seq: 2, atMs },
					},
				};
			};
			listed.rows = listed.every = [unlisted("one", 24), unlisted("two", 22)];
			listed.sources.push({ ...source, state: "ready", notSent: [] });
			answers[source.profile] = finds({ ...hit("dm-one", 1, "the pool"), createdAtMs: new Date(2026, 11, 1).getTime() });
			open();
			search("pool");
			await paused();
			expect(found().getByText(`one · Studio · ${detail}`)).toBeTruthy();
		} finally {
			setLang(previous);
		}
	});

	it("keeps the branch on the listed conversation when a second one shares its row key", async () => {
		const listedRow = row("fixer", "Fixer", "p-dure", "Done.");
		listedRow.agent!.app = { ...listedRow.agent!.app, branch: "agent/fix" };
		const direct = { ...listedRow.direct!, key: "local dm-other", conversation: "dm-other" };
		listed.rows = listed.every = [listedRow, { key: listedRow.key, waits: false, direct }];
		answers.local = finds(hit("dm-fixer", 1, "pool"), hit("dm-other", 1, "pool"));
		useWorkConversationStore.setState({ query: "pool" });
		render(<WorkConversationList />);
		await paused();
		const [first, second] = found().getAllByRole("button");
		const when = formatMoment("date", { month: "short", day: "numeric" }, direct.newest.atMs);
		expect(within(first).getByText("one · agent/fix")).toBeTruthy();
		expect(within(second).getByText(`one · ${t("work.search.lastMessage", { when })}`)).toBeTruthy();
	});

	it("shows the opened match as picked, until the person picks something else", async () => {
		seed();
		answers.local = finds(hit("dm-docs", 7, "The docs moved."), hit("dm-docs", 3, "Old docs."), hit("dm-lead", 2, "New docs."));
		const again = open();
		search("docs");
		await paused();
		const picked = () =>
			found()
				.getAllByRole("button")
				.map((item) => item.getAttribute("aria-current"));
		expect(picked()).toEqual([null, null, null]);
		fireEvent.click(found().getAllByRole("button")[1]);
		again();
		expect(picked()).toEqual([null, "true", null]);
		fireEvent.click(found().getAllByRole("button")[2]);
		again();
		expect(picked()).toEqual([null, null, "true"]);
		// The agent's own row: its conversation shows, at no message.
		fireEvent.click(found().getAllByRole("button")[0]);
		fireEvent.click(screen.getAllByRole("button", { name: /^Docs site/ })[0]);
		again();
		expect(picked()).toEqual([null, null, null]);
	});

	it("says which computers were not searched, and shows nothing of a conversation that is gone", async () => {
		seed();
		listed.sources = [
			{ profile: "local", state: "ready", notSent: [] },
			{ profile: "ssh-a", server: "Attic", state: "unreachable", notSent: [] },
			{ profile: "ssh-b", server: "Barn", state: "old", notSent: [] },
			{ profile: "ssh-c", server: "Cellar", state: "ready", notSent: [] },
		];
		answers = {
			local: finds(hit("dm-of-another-account", 1, "secret plan")),
			"ssh-a": "unreachable",
			"ssh-b": "old",
			"ssh-c": { hits: [], more: false, part: true },
		};
		open();
		search("plan");
		await paused();
		expect(screen.queryByText(/secret/)).toBeNull();
		expect(screen.getByText(t("work.search.unreachable", { computer: "Attic" }))).toBeTruthy();
		expect(screen.getByText(t("work.search.old", { computer: "Barn" }))).toBeTruthy();
		expect(screen.getByText(t("work.search.part", { computer: "Cellar" }))).toBeTruthy();
	});

	it("searches again for the same words when an agent says something new or a computer comes back", async () => {
		seed();
		listed.sources = [{ profile: "local", state: "waiting", notSent: [] }];
		answers.local = "reading";
		const again = open();
		search("redirects");
		await paused();
		expect(screen.getByText(t("work.search.searching"))).toBeTruthy();
		answers = {};
		listed.sources = [{ profile: "local", state: "ready", notSent: [] }];
		again();
		await paused();
		expect(messages.search).toHaveBeenCalledTimes(2);
		expect(screen.getByText(t("work.conversations.noMatches"))).toBeTruthy();
		answers.local = finds(hit("dm-lead", 2, "The redirects are done."));
		listed.rows = listed.every = [row("lead", "Release lead", "p-dure", "The redirects are done."), ...listed.every.slice(1)];
		again();
		await paused();
		expect(messages.search).toHaveBeenCalledTimes(3);
		expect(found().getByRole("button").textContent).toContain("The redirects are done.");
		// Nothing new: nothing is asked.
		again();
		await paused();
		expect(messages.search).toHaveBeenCalledTimes(3);
	});

	it("searches again where a match's conversation left the list, for it to be listed", async () => {
		seed();
		answers.local = finds(hit("dm-docs", 1, "Published."));
		const again = open();
		search("published");
		await paused();
		await paused();
		expect(messages.search).toHaveBeenCalledTimes(1);
		const all = listed.every;
		listed.rows = listed.every = all.filter((each) => each.key !== "local\ndocs");
		again();
		await paused();
		expect(messages.search).toHaveBeenCalledTimes(2);
		// A conversation that never comes back is not searched for without end.
		for (let at = 0; at < 3; at += 1) {
			again();
			await paused();
		}
		expect(messages.search).toHaveBeenCalledTimes(2);
	});

	it("doesn't say that nothing matches words it has not searched for yet", async () => {
		seed();
		open();
		search("zzzq");
		await paused();
		expect(screen.getByText(t("work.conversations.noMatches"))).toBeTruthy();
		search("redirects");
		expect(screen.queryByText(t("work.conversations.noMatches"))).toBeNull();
		expect(screen.getByText(t("work.search.searching"))).toBeTruthy();
	});

	it("searches for pasted words as one line", async () => {
		seed();
		open();
		search("  port\t5432 ");
		await paused();
		expect(messages.search).toHaveBeenCalledWith("local", "port 5432");
	});

	it("searches for the words the person typed on to, after each pause", async () => {
		seed();
		open();
		search("red");
		await paused();
		search("redirects");
		await paused();
		expect(messages.search.mock.calls.map(([, text]) => text)).toEqual(["red", "redirects"]);
	});
});
