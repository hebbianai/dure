// @vitest-environment jsdom

import { cleanup, fireEvent, render } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamTimeline } from "@/components/team/TeamTimeline";
import { useWorkAgentStepsRow } from "@/components/work/WorkAgentSteps";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentTimelineItemBodyV1, AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import { t } from "@/lib/i18n";
import type { TeamAgent, TeamListedConversation, TeamMessage, TeamPrincipal } from "@/lib/team/teamModel";
import type { TimelineRow } from "@/lib/team/timelineRows";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

// The agent's own conversation, as each kind of agent's reading gives it.
const reads = vi.hoisted(() => ({
	kind: "chat" as "chat" | "terminal",
	page: undefined as { rows: unknown[]; activeTurn: unknown } | undefined,
}));
vi.mock("@/lib/workspace/window/agentSessionWindowTarget", () => ({
	agentSessionWindowTarget: () => (reads.kind === "chat" ? { kind: "chat", profile: {} } : { kind: "terminal" }),
}));
vi.mock("@/components/agents/chat/useAgentChatSession", () => ({
	useAgentChatSession: () => ({ page: reads.page }),
}));
vi.mock("@/components/agents/useAgentDisplayState", async (actual) => ({
	...(await actual<object>()),
	useNativeAgentResponseState: () => ({ runtime: undefined, state: "working" }),
}));
vi.mock("@/components/agents/useNativeAgentChatState", () => ({
	useNativeAgentChatState: () => ({ ownerKey: "owner", snapshot: undefined, livePending: undefined }),
}));
vi.mock("@/lib/agents/nativeConversationView", () => ({
	nativeConversationRecord: () => ({ kind: "ended", source: { conversationId: "c-1" }, terminalEpoch: "t1" }),
}));
vi.mock("@/components/agents/useNativeAgentTranscriptPage", () => ({
	useNativeAgentTranscriptPage: () => ({ page: reads.page, older: {} }),
}));
// Rows as words, in order; a message as its number.
vi.mock("@/components/agents/chat/AgentChatVirtualTimeline", () => ({
	AgentChatVirtualTimeline: ({ items }: { items: { key: string; content: ReactNode }[] }) =>
		items.map((item) => <div key={item.key}>{item.content}</div>),
}));
vi.mock("@/components/team/TeamMessageRow", () => ({
	TeamMessageRow: ({ message }: { message: TeamMessage }) => <p>{`message ${message.seq}`}</p>,
}));

const viewer = "prn-me";
const me: TeamPrincipal = { kind: "person", id: viewer, name: "Me", handle: "me" };
const helper: TeamAgent = {
	kind: "agent",
	id: "prn-helper",
	name: "Helper",
	handle: "helper",
	owner: viewer,
	agentId: "agent-helper",
};
const listed = {
	key: "o/dm-1",
	conversation: { id: "dm-1", kind: "dm", visibility: "private", parties: [viewer, helper.id], lastSeq: 3 },
} as unknown as TeamListedConversation;

let ordinal = 0;
function row(body: AgentTimelineItemBodyV1, turnId = "t1"): AgentTimelineRowV1 {
	ordinal += 1;
	return {
		cursor: { epoch: "timeline-1", sequence: ordinal },
		item: { itemId: `item-${ordinal}`, turnId, clientMessageId: `m-${turnId}`, providerMessageId: null, body, createdAtMs: ordinal },
	};
}
const ran = (toolCallId: string, command = "pnpm test", turnId = "t1") =>
	row({ type: "tool", toolCallId, name: "Bash", state: "completed", input: { command }, output: null }, turnId);
const started = (turnId = "t1") => row({ type: "lifecycle", state: "turn_started", detail: null }, turnId);
const completed = (turnId = "t1") => row({ type: "lifecycle", state: "turn_completed", detail: null }, turnId);
/** A turn still running: two commands so far. */
const running = () => ({ rows: [started(), ran("a"), ran("b")], activeTurn: { turnId: "t1", clientMessageId: "m-t1" } });
/** A turn that ran a command and answered the person. */
const answered = () => ({
	rows: [started(), ran("a"), ran("n", 'dure notify -- "Done."'), completed()],
	activeTurn: null,
});

function Conversation({ rows }: { rows: TimelineRow[] }) {
	const extra = useWorkAgentStepsRow(listed);
	return (
		<TeamTimeline
			conversation={listed.key}
			rows={rows}
			granted={[]}
			inThread={false}
			onOpenThread={() => {}}
			extra={extra}
		/>
	);
}

/** The conversation: who wrote each message, in order. */
function conversation(authors: string[], other: TeamPrincipal = helper) {
	const messages = authors.map(
		(author, index) => ({ id: `m${index + 1}`, seq: index + 1, author, createdAtMs: index + 1 }) as TeamMessage,
	);
	const rows: TimelineRow[] = messages.map((message) => ({ kind: "message", key: message.id, message, grouped: false }));
	const source = {
		snapshot: {
			viewer,
			directory: new Map([me, other].map((principal) => [principal.id, principal])),
			messages: new Map([[listed.key, messages]]),
		},
		actions: {},
	} as unknown as Parameters<typeof TeamChannelsProvider>[0]["source"];
	return (
		<TeamChannelsProvider source={source}>
			<Conversation rows={rows} />
		</TeamChannelsProvider>
	);
}
const shows = (authors: string[], other?: TeamPrincipal) => render(conversation(authors, other));

const ranTwo = () => new RegExp(t("agents.chat.workRunMany", { count: 2 }), "i");
const fold = () => document.querySelector<HTMLDetailsElement>("[data-slot=work-agent-steps] details");
const order = () =>
	[...document.body.querySelectorAll("p, [data-slot=work-agent-steps]")].map((node) =>
		node.tagName === "P" ? node.textContent : "steps",
	);

function agentIs(display: AgentDisplayState) {
	useAgentAttention.setState({ ...useAgentAttention.getInitialState(), displayStates: { "agent-helper": display } });
}

beforeEach(() => {
	reads.kind = "chat";
	reads.page = running();
	useStore.setState({ agents: [agentFixture({ id: "agent-helper", sessionId: "session-helper" })], agentActivity: {} });
	agentIs("working");
});
afterEach(() => {
	cleanup();
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
});

describe("the steps of the turn that answers the person", () => {
	it("fold last, as the Chat folds them, while the agent responds", () => {
		shows([helper.id, viewer]);
		expect(order()).toEqual(["message 1", "message 2", "steps"]);
		expect(document.querySelector("[data-slot=work-agent-steps]")?.textContent).toMatch(ranTwo());
	});

	it("stay above the agent's answer once it answered, closed even if opened while it worked", () => {
		const { rerender } = shows([viewer]);
		fireEvent.click(fold()?.querySelector("summary") as HTMLElement);
		expect(fold()?.open).toBe(true);
		agentIs("waiting");
		reads.page = answered();
		rerender(conversation([viewer, helper.id, helper.id]));
		expect(order()).toEqual(["message 1", "steps", "message 2", "message 3"]);
		expect(fold()?.open).toBe(false);
	});

	it("above the answer are the turn's that wrote it, not a turn the agent ran on its own after", () => {
		agentIs("waiting");
		const own = [started("t2"), ran("x", "pnpm lint", "t2"), completed("t2")];
		reads.page = { rows: [...answered().rows, ...own], activeTurn: null };
		shows([viewer, helper.id]);
		expect(order()).toEqual(["message 1", "steps", "message 2"]);
		expect(document.querySelector("[data-slot=work-agent-steps]")?.textContent).toMatch(ranTwo());
	});

	it("are not an ended turn's while the agent starts another the page doesn't hold yet", () => {
		reads.page = answered();
		shows([viewer, helper.id, viewer]);
		expect(order()).toEqual(["message 1", "message 2", "message 3"]);
	});

	it("come from a terminal agent's own transcript too", () => {
		reads.kind = "terminal";
		shows([viewer]);
		expect(order()).toEqual(["message 1", "steps"]);
		expect(document.querySelector("[data-slot=work-agent-steps]")?.textContent).toMatch(ranTwo());
	});

	it("are nowhere while the person's message waits for an agent at rest, nor for an agent elsewhere", () => {
		agentIs("waiting");
		shows([helper.id, viewer]);
		expect(order()).toEqual(["message 1", "message 2"]);
		cleanup();
		agentIs("working");
		shows([viewer], { ...helper, agentId: "agent-elsewhere" });
		expect(order()).toEqual(["message 1"]);
	});

	it("are nowhere for a turn that ran no tool", () => {
		reads.page = { rows: [started()], activeTurn: { turnId: "t1", clientMessageId: "m-t1" } };
		shows([viewer]);
		expect(order()).toEqual(["message 1"]);
	});
});
