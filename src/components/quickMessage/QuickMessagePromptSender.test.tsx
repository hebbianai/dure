// @vitest-environment jsdom

import { act, cleanup, render, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useNativeAgentChatState } from "@/components/agents/useNativeAgentChatState";
import { QuickMessagePromptSender } from "@/components/quickMessage/QuickMessagePromptSender";
import { isAgentUnread, useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { nativeAgentChatDraftIdentity, nativeAgentChatOwnerKey } from "@/lib/agents/chat/nativeAgentChat";
import { nativeAgentChatRest } from "@/lib/agents/chat/nativeAgentComposer";
import { nativeTranscriptReads } from "@/lib/agents/chat/nativeTranscriptReads";
import { nativeConversationRecord } from "@/lib/agents/nativeConversationView";
import { t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { quickPromptAgent, useQuickPrompt } from "@/lib/quickMessage/quickMessagePrompt";
import { windowChatViews } from "@/lib/team/chatViews";
import { workPromptRecord } from "@/lib/work/workRowBox";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";

const mocks = vi.hoisted(() => ({ read: vi.fn(), follow: vi.fn(), send: vi.fn() }));
vi.mock("@/lib/ipc/conversations", async (actual) => ({
	...(await actual<object>()),
	readProviderConversationTranscript: (...args: unknown[]) => mocks.read(...args),
	followProviderConversationTranscript: (...args: unknown[]) => mocks.follow(...args),
}));
vi.mock("@/lib/ipc/dureAgentNativeInput", () => ({
	sendNativeAgentPrompt: (...args: unknown[]) => mocks.send(...args),
}));
vi.mock("@/components/agents/useNativeAgentInputWhileWorking", () => ({
	useNativeAgentInputWhileWorking: () => "idle_only",
}));

const ROW = "local\nagent-one";
const agent = managedAgentFixture({
	id: "agent-one",
	provider: "codex",
	sessionId: "session-one",
	runtimeBinding: managedBindingFixture({
		sessionId: "session-one",
		workspaceId: "workspace-one",
		conversationIdentity: {
			...stopFenceFixture({ terminalEpoch: "epoch-one" }),
			schemaVersion: 1,
			sessionId: "session-one",
			workspaceId: "workspace-one",
			revision: "1",
			observedThroughOutputSeq: "1",
			source: "provider_event",
			providerId: "codex",
			conversationId: "conversation-one",
		},
	}),
});
const OWNER = nativeAgentChatOwnerKey(agent);
const DRAFT = nativeAgentChatDraftIdentity(agent);

const runtimeOf = (state: AgentDisplayState, count = "1"): HmuxAgentRuntimeState => ({
	terminalEpoch: "epoch-one",
	revision: "1",
	observedThroughOutputSeq: "1",
	source: "provider_event",
	lifecycle: "running",
	activity: state === "working" ? "working" : "waiting",
	...(state === "working" ? { programStatus: { state: "working" as const } } : {}),
	attention: state === "blocked" ? "approval_required" : "none",
	turnCompletedCount: count,
});
/** The agent as its Host and the app's watcher report it. */
function agentIs(state: AgentDisplayState, count = "1") {
	act(() => {
		useAgentAttention.setState({ displayStates: { [agent.id]: state } });
		useStore.setState({ sessionAgentRuntimeState: { [agent.sessionId]: runtimeOf(state, count) } });
	});
}
/** A conversation with a question and its answer, and whatever came after. */
const history = (...entries: { role: "user" | "agent"; text: string }[]) => ({
	schemaVersion: 1,
	provider: "codex",
	conversationId: "conversation-one",
	historyComplete: true,
	finalResponse: "First answer",
	entries: [{ role: "user", text: "First question" }, { role: "agent", text: "First answer" }, ...entries],
});
const empty = () => ({ ...history(), finalResponse: null, entries: [] });

/** The box is open with the agent chosen, as the host says it. */
function wantAgent() {
	const state = useAgentAttention.getState().displayStates[agent.id] ?? "unknown";
	const runtime = useStore.getState().sessionAgentRuntimeState[agent.sessionId];
	const record = workPromptRecord(nativeConversationRecord(agent, runtime, state), state);
	if (!record) throw new Error("Work shows this agent no composer");
	act(() => useQuickPrompt.getState().want({ ...quickPromptAgent(agent, record), row: ROW }));
}
const port = () => useQuickPrompt.getState().port;
/** The composer, once it read the conversation and says what it says. */
const composer = async () => {
	await waitFor(() => {
		expect(port()).toBeDefined();
		expect(port()?.held).not.toBe("");
	});
	return port() as NonNullable<ReturnType<typeof port>>;
};
/** Asks the composer for Send, as the host does, and waits for how it
 * ended. The send starts once the composer has drawn the draft it sends. */
async function sendBy(submit: () => Promise<unknown>): Promise<unknown> {
	let asked: Promise<unknown> = Promise.resolve();
	act(() => {
		asked = submit();
	});
	let sent: unknown;
	await act(async () => {
		sent = await asked;
	});
	return sent;
}
const write = (text: string) => act(() => useStore.getState().updateChatDraft(DRAFT, (draft) => ({ ...draft, text })));
const draftText = () => useStore.getState().chatDrafts[agent.id]?.[JSON.stringify([DRAFT.backendProfileId, DRAFT.interactionSessionId])]?.text ?? "";

beforeEach(() => {
	vi.clearAllMocks();
	mocks.read.mockResolvedValue(history());
	mocks.follow.mockResolvedValue(() => {});
	mocks.send.mockResolvedValue({ terminalEpoch: "epoch-one", recordId: "1" });
	useStore.setState({ agents: [agent], chatDrafts: {} });
	agentIs("waiting");
});
afterEach(() => {
	cleanup();
	useQuickPrompt.setState(useQuickPrompt.getInitialState(), true);
	useAgentAttention.setState({ displayStates: {}, turns: {}, readMarks: {}, watchedFinishes: {} });
	useStore.setState({ agents: [], chatDrafts: {}, sessionAgentRuntimeState: {} });
	vi.restoreAllMocks();
});

describe("QuickMessagePromptSender", () => {
	it("stands only while the box is open with the agent chosen, and draws nothing", async () => {
		const { container } = render(<QuickMessagePromptSender />);
		expect(mocks.read).not.toHaveBeenCalled();
		expect(port()).toBeUndefined();

		wantAgent();
		expect((await composer()).held).toBeUndefined();
		expect(port()).toMatchObject({ row: ROW, sending: false });
		expect(container.innerHTML).toBe("");
		// It keeps the conversation's state as any surface that shows it does.
		expect(nativeTranscriptReads.snapshot(OWNER)).toBeDefined();

		// The box closed, or another was chosen: it is gone with what it held.
		act(() => useQuickPrompt.getState().want(undefined));
		expect(port()).toBeUndefined();
		expect(nativeTranscriptReads.snapshot(OWNER)).toBeUndefined();
	});

	it("takes its composer back once Work shows the agent none, and hands it again when it does", async () => {
		render(<QuickMessagePromptSender />);
		wantAgent();
		await composer();
		// Its provider signed out: Work's column says so where the composer was.
		agentIs("signedOut");
		expect(port()).toBeUndefined();
		agentIs("waiting");
		expect((await composer()).held).toBeUndefined();
	});

	it("sends the draft the pane and Work show through the agent's own composer, and what it sent is sent for them", async () => {
		render(<QuickMessagePromptSender />);
		// Work's column for the agent, under the same owner key.
		const work = renderHook(() =>
			useNativeAgentChatState(OWNER, nativeAgentChatRest({ runtime: runtimeOf("waiting"), state: "waiting" })),
		);
		wantAgent();
		const { submit } = await composer();
		write("Ship it");

		expect(await sendBy(submit)).toBe("sent");
		expect(mocks.send).toHaveBeenCalledOnce();
		expect(mocks.send).toHaveBeenCalledWith(
			{ agentId: agent.id, backendProfileId: "local", expectedTerminalEpoch: "epoch-one" },
			"Ship it",
		);
		expect(draftText()).toBe("");
		// Work's column waits for the same prompt, and so does the box: a
		// second Send is refused while the first is not shown.
		expect(work.result.current.livePending.map((prompt) => prompt.text)).toEqual(["Ship it"]);
		await waitFor(() => expect(port()?.held).toBe(t("agents.nativeChat.reason.pending")));
		write("Again");
		expect(await sendBy(submit)).toBeUndefined();
		expect(mocks.send).toHaveBeenCalledOnce();
		expect(draftText()).toBe("Again");
	});

	it("says in the composer's words why it takes no prompt, and opens by itself when it does", async () => {
		render(<QuickMessagePromptSender />);
		agentIs("working");
		wantAgent();
		expect((await composer()).held).toBe(t("agents.nativeChat.reason.working"));
		write("Next, the tests");
		expect(await sendBy((await composer()).submit)).toBeUndefined();
		expect(mocks.send).not.toHaveBeenCalled();
		expect(draftText()).toBe("Next, the tests");
		// A wait only the terminal answers: the box shows no card for it.
		agentIs("blocked");
		await waitFor(() => expect(port()?.held).toBe(t("agents.nativeChat.reason.attention")));
		// The turn ended at a prompt.
		agentIs("waiting", "2");
		await waitFor(() => expect(port()?.held).toBeUndefined());
		expect(mocks.send).not.toHaveBeenCalled();
	});

	it("says what failed on a send the backend did not take, and keeps the draft", async () => {
		mocks.send.mockRejectedValue({ code: "hmux_agent_prompt_refused" });
		render(<QuickMessagePromptSender />);
		wantAgent();
		const { submit } = await composer();
		write("Ship it");
		expect(await sendBy(submit)).toBe("failed");
		await waitFor(() =>
			expect(port()?.failure).toMatchObject({
				message: t("agents.nativeChat.error.refused"),
				detail: "hmux_agent_prompt_refused",
			}),
		);
		expect(draftText()).toBe("Ship it");
		expect(port()?.held).toBeUndefined();
	});

	it("marks nothing read", async () => {
		useAgentAttention.setState({
			turns: { [agent.id]: { terminalEpoch: "epoch-one", completed: 2 } },
			watchedFinishes: { [agent.id]: "epoch-one" },
		});
		expect(isAgentUnread(useAgentAttention.getState(), agent.id)).toBe(true);
		const marks = useAgentAttention.getState().readMarks;
		const ack = vi.spyOn(useAgentAttention.getState(), "ack");
		render(<QuickMessagePromptSender />);
		wantAgent();
		const { submit } = await composer();
		write("Ship it");
		expect(await sendBy(submit)).toBe("sent");
		expect(ack).not.toHaveBeenCalled();
		expect(useAgentAttention.getState().readMarks).toBe(marks);
		expect(isAgentUnread(useAgentAttention.getState(), agent.id)).toBe(true);
	});

	it("does not count as the person viewing the conversation", async () => {
		const said = vi.spyOn(windowChatViews, "said");
		const panes = useStore.getState().layouts;
		const { container } = render(<QuickMessagePromptSender />);
		wantAgent();
		await composer();
		// No view of a conversation is told to the windows, no pane shows the
		// agent, and nothing of it is on screen.
		expect(said).not.toHaveBeenCalled();
		expect(useStore.getState().layouts).toBe(panes);
		expect(container.innerHTML).toBe("");
	});

	it("reads the transcript once per refresh, as Work's column does, and never follows it", async () => {
		render(<QuickMessagePromptSender />);
		// Working: a surface on screen would follow what the provider writes.
		agentIs("working");
		wantAgent();
		await composer();
		expect(mocks.read).toHaveBeenCalledOnce();
		expect(mocks.follow).not.toHaveBeenCalled();
		// The turn ended: the refresh every surface reads at, once.
		agentIs("waiting", "2");
		await waitFor(() => expect(mocks.read).toHaveBeenCalledTimes(2));
		await waitFor(() => expect(port()?.held).toBeUndefined());
		expect(mocks.read).toHaveBeenCalledTimes(2);
		expect(mocks.follow).not.toHaveBeenCalled();
	});

	it("adds no read to the one Work's column for the agent made", async () => {
		// Work's column shows the agent: it holds the conversation's read.
		const release = nativeTranscriptReads.retain(OWNER);
		const work = renderHook(() =>
			useNativeAgentChatState(OWNER, nativeAgentChatRest({ runtime: runtimeOf("waiting"), state: "waiting" })),
		);
		render(<QuickMessagePromptSender />);
		wantAgent();
		await composer();
		expect(mocks.read).toHaveBeenCalledOnce();
		const before = mocks.read.mock.calls.length;
		act(() => useQuickPrompt.getState().want(undefined));
		wantAgent();
		await composer();
		// The read Work's column keeps is the one the box's composer uses.
		expect(mocks.read.mock.calls.length).toBe(before);
		expect(work.result.current.snapshot).toBeDefined();
		release();
	});

	it("tells the list that Work shows the terminal alone where the conversation has nothing to show", async () => {
		mocks.read.mockResolvedValue(empty());
		render(<QuickMessagePromptSender />);
		wantAgent();
		const read = useQuickPrompt.getState().wanted?.read as string;
		await waitFor(() => expect(useQuickPrompt.getState().none).toEqual({ [ROW]: read }));
		// Send stays off, without words, for the moment the list takes to say so.
		expect(port()?.held).toBe("");
	});
});
