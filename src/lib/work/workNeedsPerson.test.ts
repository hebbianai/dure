import { afterEach, describe, expect, it, vi } from "vitest";
import type { NeedsPerson, NeedsPersonMap } from "@/lib/agents/needsPerson";
import type { DirectConversation } from "@/lib/team/direct/directConversations";

const mocks = vi.hoisted(() => ({
	needs: new Map() as NeedsPersonMap,
	rows: [] as DirectConversation[],
	/** The backends the list was told of, by what it read of each. */
	sources: [{ profile: "local", state: "ready" }] as { profile: string; state: string }[],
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
			workspaceOf: () => undefined,
		}),
		watchDirectConversations: () => () => undefined,
		useDirectConversations: state,
	};
});

import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { readNextUp } from "@/lib/agents/nextUpNavigation";
import { waitingCount } from "@/lib/agents/waitingCount";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import { messageWaitsOn, needsPersonOnWork, workNeedsPerson } from "@/lib/work/workNeedsPerson";
import { readWorkConversationList } from "@/lib/work/workRows";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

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

describe("messageWaitsOn", () => {
	it("names the agents whose conversation ends with the person's own words", () => {
		const unnamed = { ...talk("x", "person"), with: [] };
		expect([...messageWaitsOn([talk("asked", "person"), talk("answered", "agent"), unnamed])]).toEqual(["asked"]);
	});
});

describe("workNeedsPerson", () => {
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
});
