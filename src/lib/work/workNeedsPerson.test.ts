import { afterEach, describe, expect, it, vi } from "vitest";
import type { NeedsPerson, NeedsPersonMap } from "@/lib/agents/needsPerson";
import { readRecentPage } from "@/lib/team/client/recentContract";
import type { DirectConversation } from "@/lib/team/direct/directConversations";

const mocks = vi.hoisted(() => ({
	needs: new Map() as NeedsPersonMap,
	rows: [] as DirectConversation[],
	/** The backends the list was told of, by what it read of each. */
	sources: [{ profile: "local", state: "ready" }] as { profile: string; state: string }[],
	/** The workspace each backend says it has, by profile. */
	workspaces: {} as Record<string, string>,
}));

vi.mock("@/lib/ipc", async (original) => ({
	...await original<typeof import("@/lib/ipc")>(),
	accountLoginIdentity: vi.fn(),
}));

// The needs-person authority and the person's conversations, as the stores
// would hold them: what every surface below reads.
vi.mock("@/lib/agents/needsPersonFacts", () => ({ readNeedsPerson: () => mocks.needs }));
vi.mock("@/lib/team/direct/appDirectConversations", () => {
	const state = () => ({ rows: mocks.rows, unread: 0, asking: 0, sources: mocks.sources, more: false });
	return {
		directConversations: () => ({
			getState: state,
			subscribe: () => () => undefined,
			workspaceOf: (profile: string) =>
				mocks.workspaces[profile] ? { organization: mocks.workspaces[profile] } : undefined,
		}),
		watchDirectConversations: () => () => undefined,
		useDirectConversations: state,
	};
});

import { installUnlistedManagerListing } from "@/lib/agents/unlistedManagerListing";
import { accountLoginIdentity } from "@/lib/ipc";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { readNextUp } from "@/lib/agents/nextUpNavigation";
import { readLocalUnread, readWorkUnread, waitingCount } from "@/lib/agents/waitingCount";
import { createPersonalTeamClient } from "@/lib/team/client/personalTeamClient";
import { emptyWorkspace, withAnswer } from "@/lib/team/client/workspaceState";
import { conversationKey } from "@/lib/team/teamModel";
import { needYouOnly, teamUnreadCount } from "@/lib/team/teamUnread";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import { isFinishedWorkRow } from "@/lib/work/finishedAgents";
import { needsPersonOnWork, unansweredBy, workNeedsPerson } from "@/lib/work/workNeedsPerson";
import type { FailedStart } from "@/lib/work/failedStart";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { readWorkConversationList, readWorkNeedsPerson } from "@/lib/work/workRows";
import { changeRow, noChoices, rowChoices } from "@/lib/work/workSections";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";

const EXIT: NeedsPerson = { reason: "unexpected_exit", sinceMs: 1_000 };
const APPROVAL: NeedsPerson = { reason: "approval" };

/** The person's conversation with `agentId`, its newest words by `by`. */
const talk = (agentId: string, by: "person" | "agent"): DirectConversation => ({
	conversation: `dm-${agentId}`,
	kind: "dm",
	// As the backend lists it: everyone but the reader.
	with: [{ principal: `p-${agentId}`, kind: "agent", agentId }],
	newest: { seq: 4, atMs: 5_000, author: by === "person" ? "p-person" : `p-${agentId}`, text: "", files: 0 },
	unread: 0,
	lastReadSeq: 4,
	key: `local dm-${agentId}`,
	source: { profile: "local" },
	notSent: false,
});

describe("needsPersonOnWork", () => {
	it("holds Work for an exit only while the person's message is the newest", () => {
		expect(needsPersonOnWork(EXIT, true)).toBe(true);
		expect(needsPersonOnWork(EXIT, false)).toBe(false);
	});

	it("holds it for every other need whoever spoke last, and for no need at all never", () => {
		for (const reason of ["approval", "input", "sign_in", "error"] as const) {
			expect(needsPersonOnWork({ reason }, false)).toBe(true);
		}
		expect(needsPersonOnWork(undefined, true)).toBe(false);
	});
});

describe("unansweredBy", () => {
	it("names the agents whose conversation ends with the person's own words", () => {
		const unnamed = { ...talk("x", "person"), with: [] };
		expect([...unansweredBy([talk("asked", "person"), talk("answered", "agent"), unnamed])]).toEqual(["asked"]);
	});

	it("names one that received the message too: its exit cut the answer off (#4436)", () => {
		const received = { ...talk("received", "person"), messagesReceived: true as const };
		expect([...unansweredBy([received])]).toEqual(["received"]);
		expect([...workNeedsPerson(new Map([["received", EXIT]]), [received]).keys()]).toEqual(["received"]);
	});
});

describe("workNeedsPerson", () => {
	it("drops only exits with confirmed withdrawals when reading recent conversations", () => {
		const { items } = readRecentPage({ items: [
			{ ...talk("removed", "person"), messagesWithdrawn: true },
			{ ...talk("unknown", "person"), messagesWithdrawn: "true" },
			talk("waiting", "person"),
		] });
		const needs = new Map(items.map(({ with: [agent] }) => [agent.agentId!, EXIT]));
		expect([...workNeedsPerson(needs, items).keys()]).toEqual(["unknown", "waiting"]);
	});

	it("leaves out an exit whose agent spoke last, or that the person never wrote to, and keeps the rest", () => {
		const needs = new Map([
			["asked", EXIT],
			["answered", EXIT],
			["silent", EXIT],
			["approval", APPROVAL],
		]);
		const work = workNeedsPerson(needs, [talk("asked", "person"), talk("answered", "agent"), talk("approval", "agent")]);
		expect([...work.keys()]).toEqual(["asked", "approval"]);
		expect(work.get("asked")).toBe(EXIT);
	});

	it("keeps the exit of an agent whose backend isn't read yet, which can't say whose words came last", () => {
		const needs = new Map([["answered", EXIT]]);
		expect(workNeedsPerson(needs, [talk("answered", "agent")], new Set(["answered"]))).toBe(needs);
		expect([...workNeedsPerson(needs, [talk("answered", "agent")], new Set(["other"])).keys()]).toEqual([]);
	});

	it("is the same map when it leaves nothing out, so memos on it hold", () => {
		const needs = new Map([
			["asked", EXIT],
			["approval", APPROVAL],
		]);
		expect(workNeedsPerson(needs, [talk("asked", "person")])).toBe(needs);
	});
});

describe("Work's rows and the counts that lead to them (#3407)", () => {
	const initialAgents = useStore.getState().agents;

	afterEach(() => {
		useStore.setState({ agents: initialAgents });
		useAgentAttention.setState(useAgentAttention.getInitialState(), true);
		mocks.needs = new Map();
		mocks.rows = [];
		mocks.sources = [{ profile: "local", state: "ready" }];
		mocks.workspaces = {};
		useFailedStarts.setState(useFailedStarts.getInitialState(), true);
		useTeamUnread.setState(useTeamUnread.getInitialState(), true);
		useWorkListChoices.setState(noChoices);
	});

	/** asked and answered exited on their own; done ended as asked; approval
	 * waits on an approval. */
	function seed() {
		const ids = ["asked", "answered", "done", "approval"];
		useStore.setState({
			agents: ids.map((id, at) => agentFixture({ id, name: id, sessionId: `session-${id}`, startedAtMs: at })),
		});
		useAgentAttention.setState({
			displayStates: { asked: "exited", answered: "exited", done: "exited", approval: "blocked" },
		});
		useTeamUnread.setState({ channels: 0, agents: 0, unreadFrom: [] });
		mocks.needs = new Map([
			["asked", EXIT],
			["answered", EXIT],
			["approval", APPROVAL],
		]);
		mocks.rows = [talk("asked", "person"), talk("answered", "agent"), talk("done", "person")];
	}
	const orange = () =>
		readWorkConversationList()
			.rows.filter((row) => row.waits)
			.map((row) => row.agent?.id)
			.sort();
	const nextUp = () =>
		readNextUp()
			.needsYou.map((entry) => entry.agentId)
			.sort();

	it("count the rows that wait, an exit only while the person's message is its newest", () => {
		seed();
		expect(orange()).toEqual(["approval", "asked"]);
		// The Next up chip, the Dock badge and the menu bar's count.
		expect(nextUp()).toEqual(orange());
		expect(waitingCount()).toBe(2);
	});

	it("count the exits of the agents on a backend the list hasn't read yet, and narrow the rest", () => {
		seed();
		const remote = agentFixture({
			id: "remote",
			name: "remote",
			sessionId: "session-remote",
			startedAtMs: 9,
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "server",
				interactionSessionId: "interaction-remote",
			},
		});
		useStore.setState({ agents: [...useStore.getState().agents, remote] });
		useAgentAttention.setState({
			displayStates: { ...useAgentAttention.getState().displayStates, remote: "exited" },
		});
		mocks.needs = new Map([...mocks.needs, ["remote", EXIT]]);
		const remoteTalk = { ...talk("remote", "agent"), key: "server dm-remote", source: { profile: "server" } };
		// Not read yet, or never read, or too old to keep what its agents say:
		// the list can't say whose words came last there, and the exit counts.
		for (const state of ["reading", "unreachable", "old"]) {
			mocks.sources = [
				{ profile: "local", state: "ready" },
				{ profile: "server", state },
			];
			expect(orange()).toEqual(["approval", "asked", "remote"]);
			expect(nextUp()).toEqual(orange());
			expect(waitingCount()).toBe(3);
		}
		// Its own words came last, as that server was read: narrowed once it is
		// read, and while the list reads it again or can't reach it.
		mocks.rows = [...mocks.rows, remoteTalk];
		for (const state of ["ready", "reading", "unreachable"]) {
			mocks.sources = [
				{ profile: "local", state: "ready" },
				{ profile: "server", state },
			];
			expect(orange()).toEqual(["approval", "asked"]);
			expect(nextUp()).toEqual(orange());
			expect(waitingCount()).toBe(2);
		}
		// A server too old to keep what its agents say tells nothing of them.
		mocks.sources = [
			{ profile: "local", state: "ready" },
			{ profile: "server", state: "old" },
		];
		expect(orange()).toEqual(["approval", "asked", "remote"]);
		// The list reads that server through another name for it.
		mocks.sources = [{ profile: "local", state: "ready" }];
		expect(orange()).toEqual(["approval", "asked"]);
	});

	it("count a start that failed while the person's message waits for another try (#3532)", () => {
		seed();
		const start = { name: "lost" } as FailedStart;
		const starts = (patch: Partial<FailedStart> = {}) =>
			useFailedStarts.setState({
				starts: new Map([["local\nlost", { ...start, agentId: "lost", ...patch }]]),
			});
		const counted = () => needYouOnly(readWorkNeedsPerson().keys(), useTeamUnread.getState());
		const orangeKeys = () =>
			readWorkConversationList()
				.rows.filter((row) => row.waits)
				.map((row) => row.key)
				.sort();
		mocks.rows = [...mocks.rows, talk("lost", "person")];
		expect(waitingCount()).toBe(2);
		starts();
		expect(orangeKeys()).toEqual(["local\napproval", "local\nasked", "local\nlost"]);
		expect(nextUp()).toEqual(["approval", "asked", "lost"]);
		// Hidden before, it shows while it counts; once it is removed it can go.
		const [lost] = readWorkConversationList().rows.filter((row) => row.key === "local\nlost");
		const hidden = changeRow(noChoices, { ...lost, startWaits: false }, { operation: "hide" });
		expect(rowChoices(lost, hidden)).toMatchObject({ hidden: false, canHide: false });
		// The rail, the Next up chip, the Dock badge and the menu bar's count.
		expect([counted(), nextUp().length, waitingCount()]).toEqual([3, 3, 3]);
		expect(readWorkNeedsPerson().get("lost")).toEqual({ reason: "start_failed", sinceMs: 5_000 });
		// Nothing can go on with it: no message waits.
		starts({ onlyRemove: true });
		expect(orangeKeys()).toEqual(["local\napproval", "local\nasked"]);
		expect([counted(), nextUp().length, waitingCount()]).toEqual([2, 2, 2]);
		// The app lists its agent after all.
		starts();
		useStore.setState({
			agents: [...useStore.getState().agents, agentFixture({ id: "lost", name: "lost", sessionId: "session-lost" })],
		});
		expect(orangeKeys()).toEqual(["local\napproval", "local\nasked"]);
		expect([counted(), nextUp().length, waitingCount()]).toEqual([2, 2, 2]);
	});

	it("keeps the start of another agent's order that failed, and counts it for nobody (#4436)", () => {
		seed();
		mocks.rows = [...mocks.rows, talk("lost", "agent")];
		const start = { agentId: "lost", name: "lost" } as FailedStart;
		useFailedStarts.setState({ starts: new Map([["local\nlost", start]]) });
		const lost = readWorkConversationList().rows.find(({ key }) => key === "local\nlost")!;
		expect(lost.waits).toBe(false);
		expect(nextUp()).toEqual(["approval", "asked"]);
		expect(waitingCount()).toBe(2);
		// The row, its menu and the conversation read Try again from here.
		expect(useFailedStarts.getState().starts.get(lost.key)).toBe(start);
		expect(isFinishedWorkRow(lost, noChoices, {}, new Set())).toBe(false);
	});

	it("counts another agent's order that stopped at a sign-in or a folder question, which only the person can answer (#4436)", () => {
		seed();
		mocks.rows = [...mocks.rows, talk("lost", "agent"), talk("held", "agent")];
		const start = { agentId: "lost", name: "lost", login: { provider: "claude" } } as FailedStart;
		useFailedStarts.setState({
			starts: new Map([["local\nlost", start]]),
			waits: new Map([["local\nheld", { agentId: "held", name: "held" }]]),
		});
		expect(readWorkNeedsPerson().get("lost")).toEqual({ reason: "start_failed", sinceMs: 5_000 });
		expect(readWorkNeedsPerson().get("held")).toEqual({ reason: "folder_trust", sinceMs: 5_000 });
		expect(nextUp()).toEqual(["approval", "asked", "held", "lost"]);
		expect(waitingCount()).toBe(4);
	});

	it("counts no start whose folder the person declined, and hides it until a new start (#4391)", () => {
		seed();
		const declined = (startFailedAtMs: number, patch: Partial<FailedStart> = {}) => useFailedStarts.setState({
			starts: new Map([["local\nlost", {
				agentId: "lost", name: "lost", onlyRemove: true, folderDeclined: true, startFailedAtMs, ...patch,
			} as FailedStart]]),
		});
		const read = () => readWorkConversationList().rows.find(({ key }) => key === "local\nlost")!;
		mocks.rows = [...mocks.rows, { ...talk("lost", "person"), unread: 0 }];
		declined(10);
		expect(read().waits).toBe(false);
		expect(orange()).toEqual(["approval", "asked"]);
		expect([nextUp().length, waitingCount()]).toEqual([2, 2]);
		const choices = changeRow(noChoices, read(), { operation: "hide" });
		expect(choices.hidden["local\nlost"]).toMatch(/@10$/);
		expect(rowChoices(read(), choices).hidden).toBe(true);
		// The app doesn't know of the start yet, as after a restart.
		useFailedStarts.setState({ starts: new Map() });
		expect(rowChoices(read(), choices).hidden).toBe(true);
		declined(11);
		expect(rowChoices(read(), choices).hidden).toBe(false);
		// Nor does a child of an agent, which has no conversation.
		declined(12, { agentId: "child", unlisted: { profile: "local", sinceMs: 12 } });
		expect(readWorkNeedsPerson().has("child")).toBe(false);
	});

	it("leaves the unread words of a hidden declined start out of the count (#4391)", () => {
		mocks.workspaces = { local: "here" };
		const row = { ...told("lost", "local"), unread: 2 };
		mocks.rows = [row];
		useTeamUnread.setState({
			channels: 0, agents: 2, unreadFrom: ["lost"],
			personal: new Map([[conversationKey("here", row.conversation), { unread: 2, lastSeq: row.newest.seq, agentId: "lost" }]]),
		});
		useFailedStarts.setState({
			starts: new Map([["local\nlost", { agentId: "lost", name: "lost", onlyRemove: true, folderDeclined: true, startFailedAtMs: 10 } as FailedStart]]),
		});
		expect(waitingCount()).toBe(2);
		useWorkListChoices.setState(changeRow(noChoices, readWorkConversationList().rows[0], { operation: "hide" }));
		expect(waitingCount()).toBe(0);
	});

	it("retires only the child's recovered login across Work, Next up and the app count", async () => {
		seed();
		vi.useFakeTimers();
		const accounts = useStore.getState().accounts;
		useStore.setState({ accounts: [{ id: "account", name: "Team", provider: "codex", dir: "/accounts/codex-team" }] });
		const identity = vi.mocked(accountLoginIdentity);
		identity.mockResolvedValue({ status: "unauthenticated", email: null, plan: null });
		const failed = { agentId: "login", name: "Login", login: { provider: "codex", referenceId: "codex-team" },
			authority: { profileId: "local", target: { source: "local" } } } as FailedStart;
		let answered = false;
		const install = () => installUnlistedManagerListing({
			readManagers: () => [], subscribe: () => () => {}, now: Date.now, setTimeout, clearTimeout,
			list: async (_, scope) => { scope?.child?.absent("unmanaged"); return false; },
			start: async (_, id) => id === "login" ? { is: "failed", start: failed, updatedAtMs: Date.now() - 1_000 }
				: answered ? { is: "other" } : { is: "waits", name: "Folder", updatedAtMs: 50 },
		}, (tell) => tell(new Map([["login", { profile: "local", lead: "local\napproval" }], ["held", { profile: "local", lead: "local\napproval" }]])));
		let stop = install();
		try {
			await vi.advanceTimersByTimeAsync(0);
			expect(nextUp()).toEqual(["approval", "asked", "held", "login"]);
			expect(waitingCount()).toBe(4);
			expect(readWorkNeedsPerson().get("held")?.sinceMs).toBe(50);
			expect(readWorkConversationList().rows.find(({ child }) => child?.agentId === "held")?.child?.lead).toBe("local\napproval");
			identity.mockResolvedValue({ status: "authenticated", email: null, plan: null });
			await vi.advanceTimersByTimeAsync(60_000);
			expect(identity).toHaveBeenCalledWith("codex", "/accounts/codex-team");
			expect(nextUp()).toEqual(["approval", "asked", "held"]);
			expect(waitingCount()).toBe(3);
			expect(readWorkConversationList().rows.some((row) => row.child?.agentId === "login")).toBe(false);
			stop();
			stop = install();
			await vi.advanceTimersByTimeAsync(0);
			expect(useFailedStarts.getState().starts.size).toBe(0);
			expect(waitingCount()).toBe(3);
			answered = true;
			useFailedStarts.getState().questionsChanged();
			await vi.advanceTimersByTimeAsync(0);
			expect(waitingCount()).toBe(2);
		} finally {
			stop();
			useStore.setState({ accounts });
			vi.useRealTimers();
		}
	});

	it("counts a child's folder and sign-in without a conversation, once each", () => {
		seed();
		const unlisted = { profile: "local", sinceMs: 1000 };
		const held = { name: "Folder", agentId: "held", unlisted };
		const login = { name: "Login", agentId: "login", login: { provider: "codex" }, onlyRemove: true, unlisted } as FailedStart;
		useFailedStarts.getState().keep("local\nheld", undefined, held);
		useFailedStarts.getState().keep("local\nlogin", login);
		expect(readWorkNeedsPerson().get("held")?.reason).toBe("folder_trust");
		expect(readWorkNeedsPerson().get("login")?.reason).toBe("start_failed");
		expect(waitingCount()).toBe(4);
		mocks.rows = [...mocks.rows, talk("held", "agent")];
		const rows = readWorkConversationList().rows.filter((row) => row.startWaits);
		expect(rows.map((row) => row.key).sort()).toEqual(["local\nheld", "local\nlogin"]);
		expect(rows.find((row) => row.key === "local\nlogin")?.direct).toBeUndefined();
	});

	it("count a start that waits for the person's answer about its folder, whether or not a message waits (#3460)", () => {
		seed();
		mocks.rows = [...mocks.rows, talk("held", "agent")];
		const waits = (key?: string) =>
			useFailedStarts.setState({ waits: new Map(key ? [[key, { agentId: "held", name: "held" }]] : []) });
		expect(waitingCount()).toBe(2);
		waits("local\nheld");
		const row = readWorkConversationList().rows.find(({ key }) => key === "local\nheld");
		expect(row).toMatchObject({ waits: true, startWaits: true });
		expect(readWorkNeedsPerson().get("held")).toEqual({ reason: "folder_trust", sinceMs: 5_000 });
		expect(nextUp()).toEqual(["approval", "asked", "held"]);
		expect(waitingCount()).toBe(3);
		waits();
		expect(readWorkNeedsPerson().has("held")).toBe(false);
		expect(waitingCount()).toBe(2);
	});

	const told = (agentId: string, profile: string): DirectConversation => ({
		...talk(agentId, "agent"), source: { profile }, key: `${profile} dm-${agentId}`, unread: 1, lastReadSeq: 3,
	});

	it("uses the team store's newest local message even before the row catches up", () => {
		mocks.workspaces = { local: "here", back: "here" };
		const local = { ...told("mine", "local"), unread: 2, lastReadSeq: 2 };
		mocks.rows = [local, told("mine", "back")];
		useStore.setState({ agents: [agentFixture({ id: "mine" })] });
		const publish = (unread: number, other = 0, lastSeq = 4) => {
			const listed = withAnswer(
				emptyWorkspace({ id: "here", principal: "me", personal: true }),
				{ answer: "conversations", items: [
					{ conversation: { id: "dm-mine", kind: "dm", visibility: "private", parties: ["me", "p"], lastSeq },
						lastReadSeq: lastSeq - unread, unread, mentions: 0 },
					{ conversation: { id: "dm-other", kind: "dm", visibility: "private", lastSeq: other },
						lastReadSeq: 0, unread: other, mentions: 0 },
				] },
				{ read: "conversations", replace: true },
			);
			const here = withAnswer(listed, { answer: "people", people: [
				{ kind: "agent", id: "p", name: "Mine", handle: "mine", owner: "me", agentId: "mine" },
			] }, { read: "people" });
			useTeamUnread.setState(teamUnreadCount({ workspaces: new Map([["here", here]]), read: true }, 0));
		};
		publish(2);
		const row = readWorkConversationList().rows.find((row) => row.agent)!;
		const hidden = changeRow(noChoices, row, { operation: "hide" });
		expect(waitingCount()).toBe(2);
		useWorkListChoices.setState(hidden);
		expect(readWorkUnread()).toEqual({ channels: 0, agents: 0, unreadFrom: [] });
		expect(waitingCount()).toBe(0);
		publish(1, 1);
		expect(waitingCount()).toBe(1);
		publish(0, 1);
		expect(waitingCount()).toBe(1);
		publish(3, 0, 5);
		expect(waitingCount()).toBe(3);
		mocks.rows = [{ ...local, newest: { ...local.newest, seq: 5 }, unread: 3 }];
		expect(rowChoices(readWorkConversationList().rows[0], hidden).hidden).toBe(false);
		expect(readWorkUnread()).toEqual({ channels: 0, agents: 3, unreadFrom: ["mine"] });
		expect(waitingCount()).toBe(3);
	});

	it("honors a local hide outside the loaded page, including after the agent is removed", () => {
		useStore.setState({ agents: [agentFixture({ id: "mine" })] });
		mocks.rows = [told("mine", "local")];
		useWorkListChoices.setState(changeRow(noChoices, readWorkConversationList().rows[0], { operation: "hide" }));
		mocks.rows = [];
		const publish = (lastSeq: number) => useTeamUnread.setState({
			agents: 2, unreadFrom: ["mine"],
			personal: new Map([[conversationKey("here", "dm-mine"), { unread: 2, lastSeq, agentId: "mine" }]]),
		});
		publish(4);
		expect(waitingCount()).toBe(0);
		expect(readLocalUnread().unreadFrom).toEqual([]);
		mocks.rows = Array.from({ length: 50 }, (_, i) => talk(String(i), "agent"));
		expect(waitingCount()).toBe(0);
		mocks.needs = new Map([["mine", APPROVAL]]);
		expect(waitingCount()).toBe(2);
		expect(readLocalUnread().agents).toBe(2);
		expect(readWorkUnread().unreadFrom).toEqual(["mine"]);
		mocks.needs = new Map();
		useStore.setState({ agents: [] });
		expect(waitingCount()).toBe(0);
		publish(5);
		expect(waitingCount()).toBe(2);
		expect(readLocalUnread().agents).toBe(2);
	});

	it.each(["removed", "unnamed"])("honors a local hide when the personal client omits the %s agent", async (kind) => {
		const direct = { ...told("mine", "local"), unread: 2, lastReadSeq: 2 };
		if (kind === "removed") useStore.setState({ agents: [agentFixture({ id: "mine" })] });
		mocks.rows = [kind === "removed" ? direct : { ...direct, with: [] }];
		const row = readWorkConversationList().rows[0];
		const hidden = changeRow(noChoices, row, { operation: "hide" });
		useWorkListChoices.setState(hidden);
		useStore.setState({ agents: [] });
		expect(rowChoices(readWorkConversationList().rows[0], hidden).hidden).toBe(true);

		const client = createPersonalTeamClient(
			{ organization: "here", person: "me" },
			{ query: vi.fn(), command: vi.fn(), watch: vi.fn() },
			{ known: () => [], personName: "Me" },
		);
		const people = await client.query("here", { read: "people" });
		if (!("answer" in people) || people.answer !== "people") throw new Error("Missing people");
		const listed = (lastSeq: number) => withAnswer(
			emptyWorkspace({ id: "here", principal: "me", personal: true }),
			{ answer: "conversations", items: [{
				conversation: { id: direct.conversation, kind: "dm", visibility: "private", parties: ["me", "p-mine"], lastSeq },
				lastReadSeq: 2, unread: lastSeq - 2, mentions: 0,
			}] },
			{ read: "conversations", replace: true },
		);
		const publish = (here: ReturnType<typeof listed>) =>
			useTeamUnread.setState(teamUnreadCount({ workspaces: new Map([["here", here]]), read: true }, 0), true);
		publish(withAnswer(listed(4), people, { read: "people" }));
		expect(useTeamUnread.getState().personal?.get(conversationKey("here", direct.conversation))).toEqual({
			unread: 2, lastSeq: 4, agentId: undefined,
		});
		expect([waitingCount(), readLocalUnread().agents]).toEqual([0, 0]);
		mocks.rows = [{ ...mocks.rows[0], asking: 1 }];
		expect(waitingCount()).toBe(2);
		mocks.rows = [];
		publish(listed(4));
		expect([waitingCount(), readLocalUnread().agents]).toEqual([0, 0]);
		useWorkListChoices.setState(changeRow(noChoices, { ...row, key: "local-server\nmine" }, { operation: "hide" }));
		expect([waitingCount(), readLocalUnread().agents]).toEqual([2, 2]);
		useWorkListChoices.setState(hidden);
		publish(listed(5));
		expect([waitingCount(), readLocalUnread().agents]).toEqual([3, 3]);
	});

	it("keeps a hidden reply out of both windows on an unexpected exit", () => {
		useStore.setState({ agents: [agentFixture({ id: "mine" })] });
		mocks.rows = [{ ...told("mine", "local"), unread: 2, lastReadSeq: 2 }];
		useTeamUnread.setState({
			agents: 2, unreadFrom: ["mine"],
			personal: new Map([[conversationKey("here", "dm-mine"), { unread: 2, lastSeq: 4, agentId: "mine" }]]),
		});
		useWorkListChoices.setState(changeRow(noChoices, readWorkConversationList().rows[0], { operation: "hide" }));
		mocks.needs = new Map([["mine", EXIT]]);
		expect([waitingCount(), readLocalUnread().agents]).toEqual([0, 0]);
		mocks.needs = new Map([["mine", APPROVAL]]);
		expect([waitingCount(), readLocalUnread().agents]).toEqual([2, 2]);
	});

	it("keeps the sender when another local conversation with it is still unread", () => {
		mocks.workspaces = { local: "here" };
		mocks.rows = [told("mine", "local")];
		useStore.setState({ agents: [agentFixture({ id: "mine" })] });
		const row = readWorkConversationList().rows[0];
		useTeamUnread.setState({
			channels: 0, agents: 2, unreadFrom: ["mine"],
			personal: new Map([
				[conversationKey("here", "dm-mine"), { unread: 1, lastSeq: 4, agentId: "mine" }],
				[conversationKey("here", "other"), { unread: 1, lastSeq: 4, agentId: "mine" }],
			]),
		});
		useWorkListChoices.setState(changeRow(noChoices, row, { operation: "hide" }));
		expect(readWorkUnread()).toEqual({ channels: 0, agents: 1, unreadFrom: ["mine"] });
	});

	it("keeps a reminder out of the count and a hidden conversation out after its agent is removed", () => {
		useStore.setState({ agents: [agentFixture({ id: "mine" })] });
		mocks.rows = [told("mine", "local")];
		useTeamUnread.setState({
			channels: 4, agents: 1, unreadFrom: ["mine"],
			personal: new Map([[conversationKey("local", "dm-mine"), { unread: 1, lastSeq: 4, agentId: "mine" }]]),
		});
		const row = readWorkConversationList().rows[0];
		const marked = changeRow(noChoices, row, { operation: "unread" });
		const before = readWorkUnread();
		useWorkListChoices.setState(marked);
		useWorkListChoices.setState({ folded: { other: "1" }, sections: { [row.key]: "Later" } });
		expect(readWorkUnread()).toBe(before);
		useWorkListChoices.setState(changeRow(marked, row, { operation: "hide" }));
		expect(readWorkUnread()).toEqual({ channels: 4, agents: 0, unreadFrom: [] });
		for (const attention of [{ asking: 1 }, { notSent: true }]) {
			mocks.rows = [{ ...told("mine", "local"), ...attention }];
			expect(waitingCount()).toBe(5);
		}
		mocks.rows = [told("mine", "local")];
		useStore.setState({ agents: [] });
		expect(waitingCount()).toBe(4);
		useWorkListChoices.setState(marked);
		expect(waitingCount()).toBe(5);
		useTeamUnread.setState({ channels: 4, agents: 0, unreadFrom: [] }, true);
		mocks.rows = [{ ...mocks.rows[0], unread: 0 }];
		expect(waitingCount()).toBe(4);
	});

	it("counts a server conversation once through any visible address", () => {
		mocks.workspaces = { build: "there", alias: "there" };
		const first = told("lead", "build");
		const alias = told("lead", "alias");
		mocks.rows = [first, alias];
		const row = readWorkConversationList().rows[0];
		expect(waitingCount()).toBe(1);
		useWorkListChoices.setState(changeRow(noChoices, row, { operation: "hide" }));
		expect(waitingCount()).toBe(1);
		const newer = { ...alias, newest: { ...alias.newest, seq: 5, atMs: 6_000 }, unread: 2 };
		mocks.rows = [newer, first];
		expect(waitingCount()).toBe(2);
		const second = readWorkConversationList().rows.find((row) => row.direct?.source.profile === "alias")!;
		useWorkListChoices.setState(changeRow(useWorkListChoices.getState(), second, { operation: "hide" }));
		expect(waitingCount()).toBe(0);
		mocks.rows = [newer, { ...first, newest: newer.newest, unread: 2 }];
		expect(waitingCount()).toBe(2);
	});

	it("shows a hidden server conversation again for a question, an unsent message or a waiting start", () => {
		const direct = told("worker", "build");
		mocks.rows = [direct];
		const row = readWorkConversationList().rows[0];
		useWorkListChoices.setState(changeRow(noChoices, row, { operation: "hide" }));
		expect(waitingCount()).toBe(0);
		for (const attention of [{ asking: 1 }, { notSent: true }]) {
			mocks.rows = [{ ...direct, ...attention }];
			expect(waitingCount()).toBe(1);
		}
		mocks.rows = [direct];
		useFailedStarts.getState().keep(row.key, undefined, { agentId: "worker", name: "Worker" });
		expect(readWorkUnread().unreadFrom).toEqual(["worker"]);
		expect(waitingCount()).toBe(1);
	});

	it("counts an agent once that runs through another entry to its server", () => {
		const runtimeBinding = {
			...managedBindingFixture(), source: "ssh" as const, hostId: "alias", backendProfileId: "alias",
			createIdempotencyKey: "create", commandBridgeNonce: "nonce",
		};
		useStore.setState({ agents: [agentFixture({ id: "worker", runtimeBinding })] });
		useAgentAttention.setState({ displayStates: { worker: "blocked" } });
		mocks.needs = new Map([["worker", APPROVAL]]);
		mocks.sources = [{ profile: "local", state: "ready" }, { profile: "build", state: "ready" }];
		mocks.rows = [told("worker", "build")];
		expect(waitingCount()).toBe(1);
		// A second address can also have a row of its own.
		mocks.sources = [...mocks.sources, { profile: "alias", state: "ready" }];
		mocks.workspaces = { build: "there", alias: "there" };
		mocks.rows = [...mocks.rows, told("worker", "alias")];
		expect(waitingCount()).toBe(1);
	});

	it("counts a backend's words once when two addresses reach it, this computer's too", () => {
		mocks.workspaces = { local: "here", build: "there", other: "there", back: "here" };
		mocks.rows = [told("lead", "build"), told("lead", "other"), told("mine", "back")];
		expect(waitingCount()).toBe(1);
		mocks.workspaces = {};
		mocks.rows = [...mocks.rows];
		expect(waitingCount()).toBe(3);
	});

	it("keeps the count's object while the list changes and the count doesn't", () => {
		mocks.rows = [told("lead", "build")];
		const before = readWorkUnread();
		mocks.rows = [told("lead", "build")];
		expect(readWorkUnread()).toBe(before);
		mocks.rows = [];
		expect(readWorkUnread()).not.toBe(before);
	});

	it("counts a server conversation waiting for a folder decision only once, as unread", () => {
		mocks.rows = [{ ...talk("held", "agent"), source: { profile: "build" }, key: "build dm-held", unread: 2, lastReadSeq: 2 }];
		useFailedStarts.getState().keep("build\nheld", undefined, { agentId: "held", name: "held" });
		expect(nextUp()).toEqual(["held"]);
		expect(waitingCount()).toBe(2);
		mocks.rows = [{ ...mocks.rows[0], unread: 0, lastReadSeq: 4 }];
		expect(waitingCount()).toBe(1);
	});

	it("count every exit until the list has read a backend, which can't yet say whose words came last", () => {
		seed();
		for (const sources of [[], [{ profile: "local", state: "reading" }]]) {
			mocks.sources = sources;
			mocks.rows = [];
			expect(orange()).toEqual(["answered", "approval", "asked"]);
			expect(nextUp()).toEqual(orange());
			expect(waitingCount()).toBe(3);
		}
	});

	it("marks an unlisted headless Chat row as waiting, resurfaces it from hidden, and ignores departed or non-waiting ones (#5195)", () => {
		const activity = (
			patch: Partial<{
				lifecycle: "running" | "exited";
				activity: "working" | "waiting";
				attention: "none" | "input_required" | "approval_required" | "error";
			}> = {},
		) => ({
			agentId: "headless",
			interactionSessionId: "interaction-headless",
			lifecycle: "running" as const,
			activity: "waiting" as const,
			attention: "approval_required" as const,
			attentionId: "req-1",
			timelineEpoch: "timeline-1",
			turnCompletedSequence: "0",
			...patch,
		});
		const direct = talk("headless", "agent");
		const remote: DirectConversation = {
			...direct,
			key: "ssh-box dm-headless",
			source: { profile: "ssh-box" },
		};
		const departed: DirectConversation = {
			...direct,
			with: [{ principal: "p-headless", kind: "agent", agentId: "headless", here: false }],
		};

		// Hide the remote row while idle, then verify attention resurfaces it and blocks hiding.
		useStore.setState({
			agents: [agentFixture({ id: "headless" })],
			structuredAgentRuntimeTiers: {
				local: { headless: activity() },
				"ssh-box": { headless: activity({ activity: "working", attention: "none" }) },
			},
		});
		const idleRemoteRow = readWorkConversationList([remote]).rows.find(
			(item) => item.key === "ssh-box\nheadless",
		);
		expect(idleRemoteRow).toMatchObject({ waits: false });
		const hidden = changeRow(noChoices, idleRemoteRow!, { operation: "hide" });
		expect(rowChoices(idleRemoteRow!, hidden)).toMatchObject({ hidden: true, canHide: true });

		// Listed local agent does not mask an unlisted namesake on ssh-box.
		useStore.setState({
			agents: [agentFixture({ id: "headless" })],
			structuredAgentRuntimeTiers: {
				local: { headless: activity() },
				"ssh-box": { headless: activity() },
			},
		});
		const remoteRow = readWorkConversationList([remote]).rows.find(
			(item) => item.key === "ssh-box\nheadless",
		);
		expect(remoteRow).toMatchObject({ waits: true, unlistedNeedsPerson: true });
		expect(() => changeRow(noChoices, remoteRow!, { operation: "hide" })).toThrow();
		expect(rowChoices(remoteRow!, hidden)).toMatchObject({ hidden: false, canHide: false });

		// Input and error also wait; working, exited, and departed (`here: false`) do not.
		useStore.setState({ agents: [] });
		for (const attention of ["input_required", "error"] as const) {
			useStore.setState({ structuredAgentRuntimeTiers: { local: { headless: activity({ attention }) } } });
			expect(readWorkConversationList([direct]).rows).toMatchObject([{ key: "local\nheadless", waits: true }]);
		}
		for (const patch of [
			{ activity: "working" as const, attention: "none" as const },
			{ lifecycle: "exited" as const, attention: "approval_required" as const },
		]) {
			useStore.setState({ structuredAgentRuntimeTiers: { local: { headless: activity(patch) } } });
			expect(readWorkConversationList([direct]).rows).toMatchObject([{ key: "local\nheadless", waits: false }]);
		}
		useStore.setState({ structuredAgentRuntimeTiers: { local: { headless: activity() } } });
		expect(readWorkConversationList([departed]).rows).toMatchObject([{ key: "local\nheadless", waits: false }]);
		useStore.setState({ structuredAgentRuntimeTiers: {} });
	});
});
