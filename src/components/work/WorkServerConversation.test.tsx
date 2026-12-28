// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { type ReactNode, useSyncExternalStore } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { useWorkConversations, type WorkRow } from "@/components/work/useWorkConversations";
import { WorkConversationRow } from "@/components/work/WorkConversationRow";
import { WorkConversationSource, WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import { withAgentPinned } from "@/lib/agents/agentPin";
import { t } from "@/lib/i18n";
import type { WorkspaceStatus } from "@/lib/ipc/backendWorkspace";
import type { PersonalCalls } from "@/lib/team/client/personalTeamClient";
import type { FileCalls } from "@/lib/team/client/workspaceFiles";
import { carryFirstDraft, draftAt, draftPlace, useComposerDrafts, writeFirstPlace } from "@/lib/team/composerDrafts";
import { createDirectConversations, type DirectConversations } from "@/lib/team/direct/directConversations";
import { conversationKey, type TeamParty } from "@/lib/team/teamModel";
import { READ_DEADLINE_MS } from "@/lib/work/conversationWait";
import type { FailedStart } from "@/lib/work/failedStart";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { pastedPicture } from "@/test/webkitPaste";

const held = vi.hoisted(() => ({} as { list: DirectConversations }));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	directConversations: () => held.list,
	useDirectConversations: () => useSyncExternalStore(held.list.subscribe, held.list.getState),
}));
// Every row, as a window tall enough for them shows them.
vi.mock("@/components/agents/chat/AgentChatVirtualTimeline", () => ({
	AgentChatVirtualTimeline: ({ items }: { items: { key: string; content: ReactNode }[] }) => (
		<ol>
			{items.map((item) => (
				<li key={item.key}>{item.content}</li>
			))}
		</ol>
	),
}));

const UNREACHED = { code: "team_unreachable" };
const NOT_ALLOWED = { code: "team_not_allowed" };
const OPEN: WorkspaceStatus = { says: "open", workspace: { organization: "org-server", person: "prn-me" }, files: false };
/** One whose messages can say which question they answer. */
const ASKS: WorkspaceStatus = {
	says: "open",
	workspace: { organization: "org-server", person: "prn-me" },
	files: false,
	answers: true,
};

const said = (seq: number, author: string, body: string) => ({
	id: `m-${seq}`,
	conversation: "cnv-docs",
	seq,
	author,
	body,
	mentions: [],
	clientId: `c-${seq}`,
	createdAtMs: 1_797_760_000_000 + seq,
	replies: 0,
});

/** A server's workspace as `hub_personal` lets a window ask it: the person's
 * conversations with its agents and the messages of one. Whatever else a
 * window asks never leaves the app. */
function server() {
	const there = {
		down: false,
		party: { principal: "prn-docs", kind: "agent", agentId: "agent-docs", name: "docs-site" } as TeamParty,
		/** The messages are not answered. */
		silent: false,
		asked: [] as string[],
		/** The conversation's messages. */
		messages: [said(1, "prn-docs", "Deployed the install page.")] as Record<string, unknown>[],
		/** What the person sent it. */
		commands: [] as unknown[],
		/** The backends whose connection was asked for. */
		profiles: [] as string[],
		status: vi.fn(async (): Promise<WorkspaceStatus> => (there.down ? { says: "unreachable" } : OPEN)),
		calls: undefined as unknown as PersonalCalls & FileCalls,
		/** The connection ends: the watch it held ends with it. */
		away(down = true) {
			there.down = down;
			for (const end of watches.splice(0)) end(UNREACHED);
		},
	};
	const watches: ((error: unknown) => void)[] = [];
	there.calls = {
		query: async (query) => {
			const { read } = query as { read: string };
			there.asked.push(read);
			if (there.down) throw UNREACHED;
			if (read === "recent")
				return {
					answer: {
						answer: "recent",
						with: {
							items: [
								{
									conversation: "cnv-docs",
									kind: "dm",
									with: [there.party],
									newest: { seq: 1, atMs: 1_797_760_000_001, author: "prn-docs", text: "Deployed.", files: 0 },
									unread: 1,
									lastReadSeq: 0,
								},
							],
						},
					},
				};
			if (read === "timeline") {
				if (there.silent) return new Promise(() => {});
				return {
					answer: { answer: "messages", with: { messages: there.messages, more: false } },
				};
			}
			throw NOT_ALLOWED;
		},
		command: async (command) => {
			there.commands.push(command);
			return { reply: { reply: "done" } };
		},
		upload: async () => ({ upload: "0f1e" }),
		file: async () => ({ refused: { refused: "denied" } }),
		watch: (from) => {
			if (there.down) return Promise.reject(UNREACHED);
			return from === undefined
				? Promise.resolve({ answer: { answer: "watched", with: { gap: true, events: [], cursor: "k1" } } })
				: new Promise((_resolve, reject) => watches.push(reject));
		},
	};
	return there;
}

/** The list of `there`'s conversations, and of this computer's backend
 * `here` when given: each backend asked through its own connection. */
function listOf(there: ReturnType<typeof server>, here?: ReturnType<typeof server>): DirectConversations {
	const of = (profile: string) => (profile === "server-1" ? there : (here ?? there));
	const list = createDirectConversations({
		status: (profile) => of(profile).status(),
		calls: (profile) => {
			const backend = of(profile);
			backend.profiles.push(profile);
			return backend.calls;
		},
		openWith: async () => ({ refused: { reason: "unsupported" } }),
		kept: () => ({ list: () => [], put: () => {}, drop: () => {}, onChange: () => () => {}, alone: (work) => work() }),
		onKept: () => () => {},
		personName: "You",
		shown: () => {},
		onConversation: carryFirstDraft,
		visibility: { visible: () => true, onChange: () => () => {} },
	});
	held.list = list;
	list.setSources([...(here ? [{ profile: "local" }] : []), { profile: "server-1", server: "Build server" }]);
	return list;
}

/** The row of the list as the Work screen picks it: an agent this app does
 * not run. */
const rowOf = (list: DirectConversations): WorkRow => {
	const direct = list.getState().rows.find((row) => row.source.profile === "server-1")!;
	return { key: `server-1\n${direct.conversation}`, waits: true, direct };
};

const show = (row: WorkRow) =>
	render(
		<TooltipProvider>
			<WorkConversationSource profile="server-1">
				<WorkDirectConversation row={row} />
			</WorkConversationSource>
		</TooltipProvider>,
	);

const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const reading = () => screen.queryByText(t("work.conversation.reading"));
const again = () => screen.getByRole("button", { name: t("common.retry") });
const box = () => screen.queryByPlaceholderText(t("team.composer.placeholder", { name: "docs-site" }));
/** What the conversation's messages say. */
const messages = () => [...document.querySelectorAll('[data-slot="team-message"]')].map((each) => each.textContent ?? "");
const unreachable = t("work.conversation.unreachable", { server: "Build server" });

/** A question of the server's agent, as its backend keeps it (#2825). */
const asked = (ask: Record<string, unknown>) => ({ ...said(2, "prn-docs", "May I publish the docs?"), ask });
const publishOrNot = {
	kind: "select",
	minSelections: 1,
	maxSelections: 1,
	options: [
		{ id: "publish", label: "Publish" },
		{ id: "wait", label: "Not now" },
	],
};

/** The conversation of a server whose agent asked `ask`, open beside this
 * computer's backend, whose agent asks the same. */
async function showAsked(ask: Record<string, unknown>) {
	const there = server();
	const here = server();
	for (const backend of [there, here]) {
		backend.status.mockImplementation(async () => ASKS);
		backend.messages.push(asked(ask));
	}
	const list = listOf(there, here);
	const stop = list.watch();
	await pass(2_000);
	show(rowOf(list));
	await pass(2_000);
	return { there, here, stop };
}

/** The line under the card that names the server, when there is one. */
const namesServer = () =>
	[...document.querySelectorAll('[data-slot="team-ask"] p')].find(
		(each) => each.textContent === t("team.question.permissionOn", { server: "Build server" }),
	);

beforeEach(() => {
	vi.useFakeTimers();
	vi.stubGlobal(
		"IntersectionObserver",
		class {
			observe() {}
			unobserve() {}
			disconnect() {}
			takeRecords() {
				return [];
			}
		},
	);
});
afterEach(() => {
	cleanup();
	useComposerDrafts.setState(useComposerDrafts.getInitialState());
	vi.useRealTimers();
	vi.unstubAllGlobals();
});

describe("a server agent's question (#2825)", () => {
	it("is answered on its card toward that server alone, for that conversation and question, and this computer's backend is sent nothing", async () => {
		const { there, here, stop } = await showAsked({ response: publishOrNot, state: "open" });
		fireEvent.click(screen.getByRole("button", { name: "Publish" }));
		await pass(1_000);
		expect(there.commands).toEqual([
			expect.objectContaining({
				do: "post",
				conversation: "cnv-docs",
				answers: { seq: 2, value: { kind: "select", optionIds: ["publish"] } },
			}),
		]);
		// Through that server's connection: this computer's backend, asked
		// too, is sent nothing.
		expect(new Set(there.profiles)).toEqual(new Set(["server-1"]));
		expect(new Set(here.profiles)).toEqual(new Set(["local"]));
		expect(here.commands).toEqual([]);
		stop();
	});

	it("shows its fields as plain boxes, never masked as a secret is", async () => {
		const { stop } = await showAsked({
			response: { kind: "fields", fields: [{ id: "branch", label: "Branch" }] },
			state: "open",
		});
		const box = screen.getByLabelText("Branch") as HTMLInputElement;
		expect(box.type).toBe("text");
		expect(document.querySelector('input[type="password"]')).toBeNull();
		fireEvent.change(box, { target: { value: "release" } });
		expect(box.value).toBe("release");
		stop();
	});

	it("names the server on a card that asks leave, its name whole", async () => {
		const { stop } = await showAsked({ response: publishOrNot, permission: true, state: "open" });
		const words = [...(namesServer()?.querySelectorAll("span") ?? [])].map((word) => word.textContent);
		expect(words).toEqual(["Build", "server"]);
		stop();
	});

	it("names the server under a question that asks leave in words alone", async () => {
		const { stop } = await showAsked({ permission: true, state: "open" });
		expect(messages().some((said) => said.includes("May I publish the docs?"))).toBe(true);
		expect(namesServer()).toBeDefined();
		stop();
	});

	it("names no server on a card that asks nothing of the kind", async () => {
		const { stop } = await showAsked({ response: publishOrNot, state: "open" });
		expect(document.querySelector('[data-slot="team-ask"]')).not.toBeNull();
		expect(namesServer()).toBeUndefined();
		stop();
	});
});

/** Keep the same conversation open while Work's list changes. */
function ServerConversation() {
	const { every, choices } = useWorkConversations();
	const row = every.find((each) => each.direct?.source.profile === "server-1")!;
	return (
		<TooltipProvider>
			<WorkConversationRow
				row={row}
				menu={{ choices, names: [], shortId: (id) => id }}
				under={false}
				pinMark={false}
				markedUnread={false}
				selected
				onSelect={() => {}}
			/>
			<WorkConversationSource profile="server-1">
				<WorkDirectConversation row={row} />
			</WorkConversationSource>
		</TooltipProvider>
	);
}

function SelectedAgent({ id }: { id: string }) {
	const { every } = useWorkConversations();
	const row = every.find((each) => each.agent?.id === id && each.agent.profile === "server-1");
	return (
		<TooltipProvider>
			<WorkConversationSource profile={row?.direct?.source.profile}>
				<WorkDirectConversation row={row} />
			</WorkConversationSource>
		</TooltipProvider>
	);
}

// A saved direct conversation behind several pages on the same host.
function olderConversation(pages = 1) {
	const there = server();
	const { query } = there.calls;
	there.calls.query = async (asked) => {
		const { read, after } = asked as { read: string; after?: { atMs: number } };
		const start = after ? 1_797_760_010_001 - after.atMs : 0;
		if (read !== "recent" || start >= pages * 50) return query(asked);
		const items = Array.from({ length: 50 }, (_, i) => ({
			conversation: `cnv-new-${start + i}`,
			kind: "dm",
			with: [{ principal: `p-${start + i}`, kind: "agent", agentId: `new-${start + i}` }],
			newest: { seq: 1, atMs: 1_797_760_010_000 - start - i, author: `p-${start + i}`, text: "New", files: 0 },
			unread: 0,
			lastReadSeq: 1,
		}));
		const next = { atMs: items[49].newest.atMs, conversation: items[49].conversation };
		return { answer: { answer: "recent", with: { items, next } } };
	};
	return there;
}

describe("a saved Work conversation outside the first page (#4415)", () => {
	const { agents, pinnedPanes } = useStore.getState();
	const app = agentFixture({
		id: "agent-docs",
		displayName: "Reviewer",
		provider: "codex",
		runtimeBinding: managedBindingFixture({ backendProfileId: "server-1" }),
	});
	beforeEach(() => {
		useStore.setState({ agents: [app], pinnedPanes: withAgentPinned({}, "server-1", app.id, true) });
	});
	afterEach(() => {
		localStorage.clear();
		useStore.setState({ agents, pinnedPanes });
	});

	it("keeps unsent words and files in the box when the agent writes first", async () => {
		const there = server();
		there.status.mockResolvedValueOnce({ says: "empty" }).mockResolvedValue({ ...OPEN, files: true });
		useStore.setState({ agents: [{ ...app, provider: "gemini" }] });
		const list = listOf(there);
		const stop = list.watch();
		await pass(0);
		render(<SelectedAgent id={app.id} />);
		const composer = () => screen.getByPlaceholderText(t("team.composer.placeholder", { name: "Reviewer" }));
		fireEvent.change(composer(), { target: { value: "Check the examples too" } });
		fireEvent.paste(composer(), pastedPicture());
		await pass(0);
		expect(composer()).toHaveProperty("value", "Check the examples too");
		expect(screen.getByText("image.png")).toBeTruthy();
		await pass(10_000);
		await pass(2_000);
		expect(messages()[0]).toContain("Deployed the install page.");
		expect.soft(composer()).toHaveProperty("value", "Check the examples too");
		expect.soft(screen.queryByText("image.png")).toBeTruthy();
		expect(there.commands.every((op) => (op as { do: string }).do === "mark_read")).toBe(true);
		stop();
	});

	it("keeps a refused or blocked first-message draft visible and never pulls it in later when the conversation draft clears", async () => {
		const there = server();
		there.status.mockResolvedValueOnce({ says: "empty" }).mockResolvedValue({ ...OPEN, files: true });
		useStore.setState({ agents: [{ ...app, provider: "gemini" }] });
		const from = writeFirstPlace("server-1", app.id);
		const to = draftPlace(conversationKey("org-server", "cnv-docs"));
		useComposerDrafts.getState().change(from, () => ({ body: "First box words" }));
		useComposerDrafts.getState().change(to, () => ({ body: "Already in conversation" }));
		const list = listOf(there);
		const stop = list.watch();
		await pass(0);
		render(<SelectedAgent id={app.id} />);
		await pass(10_000);
		await pass(2_000);
		expect(messages()[0]).toContain("Deployed the install page.");
		// Neither draft is lost: both boxes stay visible when destination was non-empty.
		const boxes = screen.getAllByPlaceholderText(t("team.composer.placeholder", { name: "Reviewer" }));
		expect(boxes.map((el) => (el as HTMLTextAreaElement).value)).toEqual([
			"First box words",
			"Already in conversation",
		]);
		// Clearing the conversation draft later must not pull the leftover first draft into it.
		fireEvent.change(boxes[1], { target: { value: "" } });
		expect(draftAt(useComposerDrafts.getState(), to).body).toBe("");
		expect(draftAt(useComposerDrafts.getState(), from).body).toBe("First box words");
		stop();
	});

	it("carries an unsent first-message draft when the conversation appears even while Work is not mounted", async () => {
		const there = server();
		there.status.mockResolvedValueOnce({ says: "empty" }).mockResolvedValue(OPEN);
		const from = writeFirstPlace("server-1", app.id);
		const to = draftPlace(conversationKey("org-server", "cnv-docs"));
		useComposerDrafts.getState().change(from, () => ({ body: "Quick message draft" }));
		const list = listOf(there);
		const stop = list.watch();
		await pass(10_000);
		expect(useComposerDrafts.getState().drafts.has(from)).toBe(false);
		expect(draftAt(useComposerDrafts.getState(), to).body).toBe("Quick message draft");
		stop();
	});

	it("finds an existing pinned conversation on page five only on the selected backend", async () => {
		const there = olderConversation(4);
		const here = olderConversation();
		const list = listOf(there, here);
		const stop = list.watch();
		await pass(2_000);
		expect(list.getState().rows).toHaveLength(100);
		render(<SelectedAgent id={app.id} />);
		for (let i = 0; i < 6; i++) await pass(1_000);
		expect(messages()[0]).toContain("Deployed the install page.");
		expect(list.getState().rows.filter((row) => row.conversation === "cnv-docs").map((row) => row.source.profile))
			.toEqual(["server-1"]);
		expect(here.asked).toEqual([]);
		expect(there.commands.some((op) => (op as { do: string }).do === "post")).toBe(false);
		stop();
	});

	it("opens the saved DM beyond 1,000 on a supporting host without paging through other agents", async () => {
		const there = olderConversation(20);
		there.status = vi.fn(async () => ({ ...OPEN, directWith: true as const }));
		const { query } = there.calls;
		const reads: unknown[] = [];
		there.calls.query = async (asked) => {
			const { read, after } = asked as { read: string; after?: unknown };
			if (read === "direct_with") {
				reads.push(asked);
				return query({ read: "recent", after: { atMs: 1_797_760_009_001 } });
			}
			if (read === "recent" && after) reads.push(asked);
			return query(asked);
		};
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		render(<SelectedAgent id={app.id} />);
		await pass(2_000);
		expect(messages()[0]).toContain("Deployed the install page.");
		expect(reads).toEqual([{ read: "direct_with", agentId: app.id }]);
		expect(list.getState().rows).toHaveLength(51);
		expect(there.commands.every((op) => (op as { do: string }).do === "mark_read")).toBe(true);
		stop();
	});

	it("offers the first write for an empty indexed answer without opening or sending", async () => {
		const there = olderConversation(20);
		there.status = vi.fn(async () => ({ ...OPEN, directWith: true as const }));
		const { query } = there.calls;
		const reads: unknown[] = [];
		there.calls.query = async (asked) => {
			if ((asked as { read: string }).read !== "direct_with") return query(asked);
			reads.push(asked);
			return { answer: { answer: "recent", with: { items: [] } } };
		};
		useStore.setState({ agents: [{ ...app, provider: "gemini" }] });
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		render(<SelectedAgent id={app.id} />);
		await pass(2_000);
		expect(reads).toEqual([{ read: "direct_with", agentId: app.id }]);
		expect(screen.getByText(t("work.conversation.nothingYet"))).toBeTruthy();
		expect(there.commands).toEqual([]);
		stop();
	});

	it("keeps a failed lookup open for recovery without offering to write first", async () => {
		const there = olderConversation();
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		there.down = true;
		render(<SelectedAgent id={app.id} />);
		await pass(2_000);
		expect(screen.queryByText(t("work.conversation.nothingYet"))).toBeNull();
		expect(there.commands).toEqual([]);
		there.down = false;
		for (let i = 0; i < 5; i++) await pass(2_000);
		expect(messages()[0]).toContain("Deployed the install page.");
		stop();
	});

	it("does not switch the person's new selection back when the old page arrives", async () => {
		const there = olderConversation();
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		const { query } = there.calls;
		let release!: () => void;
		const pending = new Promise<void>((done) => { release = done; });
		there.calls.query = async (asked) => {
			await pending;
			return query(asked);
		};
		const other = agentFixture({
			id: "agent-unwritten",
			displayName: "Fresh",
			provider: "gemini",
			sessionId: "new-session",
			runtimeBinding: managedBindingFixture({ backendProfileId: "server-1", sessionId: "new-session" }),
		});
		useStore.setState({ agents: [app, other] });
		const view = render(<SelectedAgent id={app.id} />);
		await pass(0);
		expect(reading()).toBeTruthy();
		view.rerender(<SelectedAgent id={other.id} />);
		release();
		await pass(2_000);
		expect(messages()).toEqual([]);
		expect(screen.getByText(t("work.conversation.nothingYet"))).toBeTruthy();
		expect(there.commands).toEqual([]);
		stop();
	});
});

describe("Work message authors (#3136)", () => {
	const original = useStore.getState().agents;
	afterEach(() => {
		localStorage.clear();
		useStore.setState({ agents: original });
	});

	async function showReply(there: ReturnType<typeof server>, here?: ReturnType<typeof server>) {
		there.messages.push({ ...said(2, "prn-me", "Thanks"), answers: { seq: 1 } });
		const list = listOf(there, here);
		const stop = list.watch();
		await pass(2_000);
		render(<ServerConversation />);
		await pass(2_000);
		return { list, stop };
	}

	function expectAuthor(name: string, icon: string) {
		expect(document.querySelector('[data-slot="work-row-name"]')?.textContent).toBe(name);
		expect(screen.getByRole("heading", { level: 1 }).textContent).toBe(name);
		const article = screen.getAllByRole("article")[0];
		expect(article.querySelector("header > span")?.textContent).toBe(name);
		expect(article.getAttribute("aria-label")).toBe(name);
		expect(article.querySelector(icon)).not.toBeNull();
		expect(article.querySelector('[data-slot="team-name-unknown"], [data-slot="team-avatar-unknown"]')).toBeNull();
		const quote = t("team.message.quote", { name, words: "Deployed the install page." });
		expect(screen.getByRole("button", { name: quote }).title).toBe(quote);
	}

	it.each([
		{ change: "a rename", party: { name: "editor" }, expected: "editor" },
		{ change: "removal with a kept name", party: { here: false, name: "Last name" }, expected: "Last name" },
		{ change: "removal without a kept name", party: { here: false }, expected: "agent-docs" },
		{ change: "removal with a blank name", party: { here: false, name: " " }, expected: "agent-docs" },
	])("follows the list through $change without a pane, even with the same id locally", async ({ party, expected }) => {
		const here = server();
		const there = server();
		there.party.name = "reviewer";
		useStore.setState({ agents: [agentFixture({ id: "agent-docs", displayName: "Local", provider: "claude" })] });
		const { list, stop } = await showReply(there, here);
		expectAuthor("reviewer", ".lucide-bot");

		// The list reads again while the open workspace still holds the old people.
		stop();
		there.party = { principal: "prn-docs", kind: "agent", agentId: "agent-docs", ...party };
		const finish = list.watch();
		await pass(0);
		expectAuthor(expected, ".lucide-bot");
		finish();
	});

	it("follows the pane title and provider when the app lists the agent", async () => {
		const app = agentFixture({
			id: "agent-docs",
			provider: "codex",
			displayName: "Reviewer",
			runtimeBinding: managedBindingFixture({ backendProfileId: "server-1" }),
		});
		useStore.setState({ agents: [app] });
		const { stop } = await showReply(server());
		expectAuthor("Reviewer", '[data-provider="codex"]');
		act(() => useStore.setState({ agents: [{ ...app, displayName: "Editor" }] }));
		expectAuthor("Editor", '[data-provider="codex"]');
		stop();
	});
});

describe("a conversation with an agent on a server", () => {
	it("opens: its messages show, and the person can answer", async () => {
		const there = server();
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		show(rowOf(list));
		await pass(2_000);
		expect(messages()).toHaveLength(1);
		expect(messages()[0]).toContain("Deployed the install page.");
		expect(reading()).toBeNull();
		expect(screen.getByPlaceholderText(t("team.composer.placeholder", { name: "docs-site" }))).toBeTruthy();
		// Only what a server is asked was asked of it.
		expect(new Set(there.asked)).toEqual(new Set(["recent", "timeline"]));
		stop();
	});

	it("has no box once the person didn't trust its agent's folder, and keeps its messages (#3460)", async () => {
		const list = listOf(server());
		const stop = list.watch();
		await pass(2_000);
		const row = rowOf(list);
		show(row);
		await pass(2_000);
		const keep = (start?: Partial<FailedStart>) => act(() => useFailedStarts.getState().keep(row.key, start as FailedStart | undefined));
		keep({ onlyRemove: true });
		expect(box()).toBeTruthy();
		keep({ onlyRemove: true, folderDeclined: true });
		expect(box()).toBeNull();
		expect(messages()).toHaveLength(1);
		expect(screen.getByText(t("agents.startFailure.folderNotTrusted"))).toBeTruthy();
		keep();
		stop();
	});

	it("says that the server can't be reached, by the person's name for it, and reads when it is back", async () => {
		const there = server();
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		const row = rowOf(list);
		// The server goes away before its conversation was opened.
		there.away();
		await pass(1_000);
		show(row);
		await pass(1_000);
		expect(reading()).toBeNull();
		expect(screen.getByRole("status").textContent).toContain(unreachable);
		// Still away: asked again at once, and said again.
		const asked = there.status.mock.calls.length;
		fireEvent.click(again());
		await pass(100);
		expect(there.status.mock.calls.length).toBe(asked + 1);
		expect(screen.getByRole("status").textContent).toContain(unreachable);
		// Back: the same button reads it.
		there.down = false;
		fireEvent.click(again());
		await pass(3_000);
		expect(messages()[0]).toContain("Deployed the install page.");
		expect(screen.queryByText(unreachable)).toBeNull();
		stop();
	});

	it("waits quietly for a slow server and catches up even if the new cursor skips the answer", async () => {
		const there = server();
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		show(rowOf(list));
		await pass(2_000);
		let answer!: (page: unknown) => void;
		const pending = new Promise((resolve) => { answer = resolve; });
		there.calls.watch = vi.fn().mockReturnValueOnce(pending).mockReturnValue(new Promise(() => {}));
		await pass(20_001);
		there.away(false);
		await pass(READ_DEADLINE_MS - 1);
		expect(there.status).toHaveBeenCalledTimes(2);
		expect(screen.queryByRole("status")).toBeNull();
		await pass(1);
		expect(screen.getByRole("status").textContent).toBe(t("work.conversation.busyServer", { server: "Build server" }));
		expect(screen.queryByRole("button", { name: t("common.retry") })).toBeNull();
		there.messages.push(said(2, "prn-docs", "First part."), said(3, "prn-docs", "Final answer."));
		answer({ answer: { answer: "watched", with: { gap: false, events: [], cursor: "k9" } } });
		await pass(0);
		expect(screen.queryByRole("status")).toBeNull();
		expect(messages()).toEqual(["Deployed", "First part.", "Final answer."].map((text) => expect.stringContaining(text)));
		stop();
	});

	it("keeps what was read when the server goes away, and says so with the way to try again", async () => {
		const there = server();
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		show(rowOf(list));
		await pass(2_000);
		expect(messages()).toHaveLength(1);
		there.away();
		await pass(1_000);
		expect(messages()[0]).toContain("Deployed the install page.");
		expect(screen.getByRole("status").textContent).toContain(unreachable);
		// Back, and tried again: nothing is said of it any more.
		there.down = false;
		fireEvent.click(again());
		await pass(3_000);
		expect(messages()[0]).toContain("Deployed the install page.");
		expect(screen.queryByText(unreachable)).toBeNull();
		stop();
	});

	it("never stays at Reading: one that is not read in time says so, with the way to try again", async () => {
		const there = server();
		there.silent = true;
		const list = listOf(there);
		const stop = list.watch();
		await pass(2_000);
		show(rowOf(list));
		await pass(READ_DEADLINE_MS - 3_000);
		expect(reading()).not.toBeNull();
		// No box in any wait: there is nothing to answer yet.
		expect(box()).toBeNull();
		await pass(3_000);
		expect(reading()).toBeNull();
		expect(screen.getByRole("status").textContent).toContain(t("work.conversation.notRead"));
		expect(box()).toBeNull();
		// Tried again, it is read from the start.
		there.silent = false;
		fireEvent.click(again());
		await pass(2_000);
		expect(messages()[0]).toContain("Deployed the install page.");
		expect(box()).not.toBeNull();
		stop();
	});
});
