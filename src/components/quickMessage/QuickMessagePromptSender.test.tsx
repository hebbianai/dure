// @vitest-environment jsdom

import { act, cleanup, render, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useNativeAgentChatState } from "@/components/agents/useNativeAgentChatState";
import { useNativeAgentTranscriptPage } from "@/components/agents/useNativeAgentTranscriptPage";
import { QuickMessagePromptSender } from "@/components/quickMessage/QuickMessagePromptSender";
import { isAgentUnread, useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import {
	nativeAgentChatDraftIdentity,
	nativeAgentChatOwnerKey,
	nativeAgentChatRefreshCursor,
} from "@/lib/agents/chat/nativeAgentChat";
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
const noComposer = (): never => {
	throw new Error("Work shows this agent no composer");
};
/** Work's column for the agent as its Host reports it now, reading its
 * conversation as that column reads it (WorkConversation.tsx): on screen,
 * so it also follows what the provider writes while the agent works. */
function workColumn() {
	return renderHook(() => {
		const state = useAgentAttention((attention) => attention.displayStates[agent.id]) ?? "unknown";
		const runtime = useStore((store) => store.sessionAgentRuntimeState[agent.sessionId]);
		const chat = useNativeAgentChatState(OWNER, nativeAgentChatRest({ runtime, state }));
		const record = workPromptRecord(nativeConversationRecord(agent, runtime, state), state) ?? noComposer();
		const { page } = useNativeAgentTranscriptPage({
			source: record.source,
			ownerKey: OWNER,
			snapshot: chat.snapshot,
			terminalEpoch: record.terminalEpoch,
			turnCompletedCount: record.runtime.turnCompletedCount,
			working: record.working,
			busy: record.runtime.activity === "working",
			pending: chat.livePending,
		});
		return { chat, page };
	});
}
/** The refresh every surface reads the agent's conversation at, while it
 * waits with `count` turns finished. */
const refreshAt = (count: string) => ({
	source: { provider: "codex", conversationId: "conversation-one" },
	cursor: nativeAgentChatRefreshCursor({
		conversationId: "conversation-one",
		terminalEpoch: "epoch-one",
		turnCompletedCount: count,
		working: false,
	}),
	turnCompletedCount: count,
});
/** A read that answers when the test says. */
function laterRead() {
	let answer: (value: unknown) => void = () => {};
	let fail: (reason: unknown) => void = () => {};
	mocks.read.mockReturnValueOnce(
		new Promise((resolve, reject) => {
			answer = resolve;
			fail = reject;
		}),
	);
	return { answer: (value: unknown) => act(async () => answer(value)), fail: () => act(async () => fail(new Error("unreadable"))) };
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
		// Read, it says so no longer that nothing says yet whether it sends.
		expect(port()?.unread).toBeUndefined();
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

	it("leads into Dure where the agent has reported nothing since its start (#4104)", async () => {
		mocks.send.mockRejectedValue({ code: "agent_runtime_native_not_idle" });
		render(<QuickMessagePromptSender />);
		useStore.setState({
			sessionAgentRuntimeState: {
				[agent.sessionId]: { ...runtimeOf("waiting"), source: "process_lifecycle" },
			},
		});
		wantAgent();
		const { submit } = await composer();
		write("Ship it");
		expect(await sendBy(submit)).toBe("failed");
		await waitFor(() => expect(port()?.inDure).toBe(t("agents.nativeChat.error.notReported")));
		expect(port()?.failure).toBeUndefined();
		expect(draftText()).toBe("Ship it");
	});

	// Nothing the composer runs marks an agent read today. This guards
	// against a later addition, by the function the agent's pane acknowledges
	// with (useAgentPaneAttentionAck) and by the marks themselves.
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

	// Nothing the composer runs says a view today either. This guards against
	// a later addition, by the function every window says what it shows with
	// (chatViews.ts) and by the layout no pane of the agent is added to.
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

	it("adds no read to the ones Work's column for the agent makes, at any refresh", async () => {
		// Work's column shows the agent while it works: it reads it, and
		// follows it, which reads once more as it begins.
		const settled = () => act(async () => void (await new Promise((resolve) => setTimeout(resolve, 20))));
		agentIs("working");
		const work = workColumn();
		await waitFor(() => expect(work.result.current.page?.rows.length).toBeGreaterThan(0));
		await settled();
		const made = mocks.read.mock.calls.length;
		expect(made).toBeGreaterThan(0);
		render(<QuickMessagePromptSender />);
		wantAgent();
		expect((await composer()).held).toBe(t("agents.nativeChat.reason.working"));
		await settled();
		// The reads the column made are the ones the box's composer uses: it
		// asks at the column's own refresh, so for none of its own.
		expect(mocks.read.mock.calls.length).toBe(made);
		// The turn ended: one read for both, at the refresh both moved to.
		agentIs("waiting", "2");
		await waitFor(() => expect(port()?.held).toBeUndefined());
		await settled();
		expect(mocks.read.mock.calls.length).toBe(made + 1);
		// The box closed and opened again on the agent: still none of its own.
		act(() => useQuickPrompt.getState().want(undefined));
		wantAgent();
		await composer();
		await settled();
		expect(mocks.read.mock.calls.length).toBe(made + 1);
		expect(work.result.current.chat.snapshot).toBeDefined();
	});

	it("takes a Send it was asked for and never ran as not sent, when it goes first", async () => {
		render(<QuickMessagePromptSender />);
		wantAgent();
		const { submit } = await composer();
		write("Ship it");
		let sent: unknown = "unanswered";
		// The box closed, or chose another, before the composer drew the draft.
		act(() => {
			void submit().then((how) => {
				sent = how;
			});
			useQuickPrompt.getState().want(undefined);
		});
		await act(async () => {});
		expect(sent).toBeUndefined();
		expect(mocks.send).not.toHaveBeenCalled();
		expect(draftText()).toBe("Ship it");
	});

	it("keeps its composer, taking no prompt and saying so as the composer does, while the agent's Host says nothing of it", async () => {
		render(<QuickMessagePromptSender />);
		wantAgent();
		await composer();
		write("Ship it");
		// The Host's report of the session is gone for a moment (a reconnect).
		act(() => useStore.setState({ sessionAgentRuntimeState: {} }));
		expect(port()).toMatchObject({ row: ROW, held: t("agents.nativeChat.reason.unavailable"), sending: false });
		expect(port()?.unread).toBeUndefined();
		expect(port()?.failure).toBeUndefined();
		expect(await sendBy((port() as NonNullable<ReturnType<typeof port>>).submit)).toBeUndefined();
		expect(mocks.send).not.toHaveBeenCalled();
		expect(draftText()).toBe("Ship it");
		// Another terminal generation than the agent's record names: the same.
		act(() =>
			useStore.setState({ sessionAgentRuntimeState: { [agent.sessionId]: { ...runtimeOf("waiting"), terminalEpoch: "epoch-two" } } }),
		);
		expect(port()?.held).toBe(t("agents.nativeChat.reason.unavailable"));
		// Back: Send opens by itself.
		agentIs("waiting");
		await waitFor(() => expect(port()?.held).toBeUndefined());
		expect(useQuickPrompt.getState().none).toEqual({});
	});

	it("tells the list that Work shows the terminal alone where the conversation has nothing to show", async () => {
		mocks.read.mockResolvedValue(empty());
		render(<QuickMessagePromptSender />);
		wantAgent();
		const read = useQuickPrompt.getState().wanted?.read as string;
		await waitFor(() => expect(useQuickPrompt.getState().none).toEqual({ [ROW]: read }));
		// Send stays off, without words, for the moment the list takes to say so.
		expect(port()).toMatchObject({ held: "", unread: true });
	});

	it("does not take a failure an earlier read left behind for what Work shows now", async () => {
		// The agent's pane keeps the conversation's reads, and reads none of
		// them in its terminal view: one that failed is still there.
		const release = nativeTranscriptReads.retain(OWNER);
		mocks.read.mockRejectedValueOnce(new Error("unreadable"));
		act(() => nativeTranscriptReads.readAt(OWNER, refreshAt("1")));
		await waitFor(() => expect(nativeTranscriptReads.readFailure(OWNER)).toBeDefined());
		const now = laterRead();
		render(<QuickMessagePromptSender />);
		wantAgent();
		await waitFor(() => expect(port()).toBeDefined());
		// The read it asked for has not answered: Send is off, it says that
		// nothing says yet whether it sends, and nothing of what Work shows.
		expect(port()).toMatchObject({ held: "", unread: true });
		expect(useQuickPrompt.getState().none).toEqual({});
		await now.answer(history());
		expect((await composer()).held).toBeUndefined();
		expect(port()?.unread).toBeUndefined();
		expect(useQuickPrompt.getState().none).toEqual({});
		release();
	});

	it("does not take the rows of an earlier refresh for what Work shows now", async () => {
		// Read while the agent was fresh: nothing of its conversation to show.
		const release = nativeTranscriptReads.retain(OWNER);
		mocks.read.mockResolvedValueOnce(empty());
		act(() => nativeTranscriptReads.readAt(OWNER, refreshAt("0")));
		await waitFor(() => expect(nativeTranscriptReads.snapshot(OWNER)).toBeDefined());
		const now = laterRead();
		render(<QuickMessagePromptSender />);
		wantAgent();
		await waitFor(() => expect(port()).toBeDefined());
		expect(port()?.held).toBe("");
		expect(useQuickPrompt.getState().none).toEqual({});
		await now.answer(history());
		expect((await composer()).held).toBeUndefined();
		expect(useQuickPrompt.getState().none).toEqual({});
		release();
	});

	it("tells the list that Work shows the terminal alone when the read it asked for fails, also after an earlier one failed", async () => {
		const release = nativeTranscriptReads.retain(OWNER);
		mocks.read.mockRejectedValueOnce(new Error("unreadable"));
		act(() => nativeTranscriptReads.readAt(OWNER, refreshAt("1")));
		await waitFor(() => expect(nativeTranscriptReads.readFailure(OWNER)).toBeDefined());
		const now = laterRead();
		render(<QuickMessagePromptSender />);
		wantAgent();
		const read = useQuickPrompt.getState().wanted?.read as string;
		await waitFor(() => expect(port()).toBeDefined());
		expect(useQuickPrompt.getState().none).toEqual({});
		await now.fail();
		await waitFor(() => expect(useQuickPrompt.getState().none).toEqual({ [ROW]: read }));
		release();
	});
});
