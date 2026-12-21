// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type { AgentPendingRequestV1 } from "@/lib/agents/chat/agentConversationContract";
import { t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { useStore } from "@/store";
import {
	agentFixture,
	managedAgentFixture,
	managedBindingFixture,
} from "@/test/agentFixtures";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import type { Agent } from "@/types";

const mocks = vi.hoisted(() => ({
	approve: vi.fn(),
	pick: vi.fn(),
	open: vi.fn(),
	chatSession: vi.fn(),
}));
vi.mock("@/lib/ipc/dureAgentNativeInput", () => ({
	answerNativeAgentApproval: (...args: unknown[]) => mocks.approve(...args),
	answerNativeAgentQuestion: (...args: unknown[]) => mocks.pick(...args),
}));
vi.mock("@/lib/workspace/window/windows", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/window/windows")>()),
	openAgentSessionWindow: (...args: unknown[]) => mocks.open(...args),
}));
vi.mock("@/components/agents/chat/useAgentChatSession", () => ({
	useAgentChatSession: (...args: unknown[]) => mocks.chatSession(...args),
}));

import { WorkAgentAsks } from "@/components/work/WorkAgentAsks";

const helper = managedAgentFixture({
	id: "helper",
	sessionId: "s-helper",
	runtimeBinding: managedBindingFixture({ sessionId: "s-helper" }),
});

const idle: HmuxAgentRuntimeState = {
	terminalEpoch: "epoch-1",
	revision: "1",
	observedThroughOutputSeq: "1",
	lifecycle: "running",
	activity: "waiting",
	attention: "none",
	source: "provider_event",
};

const asking: Partial<HmuxAgentRuntimeState> = {
	attention: "approval_required",
	attentionId: "attention-7",
	approvalRequest: {
		toolName: "Bash",
		summary: "pnpm db:migrate",
		choices: ["approve", "deny"],
		dialogName: "approve Bash: pnpm db:migrate",
	},
};

/** The Host's runtime for the helper, shown as `display`. */
function runtime(
	patch: Partial<HmuxAgentRuntimeState>,
	display: AgentDisplayState = "waiting",
	agentId = "helper",
) {
	act(() => {
		useStore.setState({
			sessionAgentRuntimeState: { "s-helper": { ...idle, ...patch } },
		});
		useAgentAttention.setState({ displayStates: { [agentId]: display } });
	});
}

const shows = (agent: Agent = helper) =>
	render(
		<WorkAgentAsks
			agent={agent}
			title="Helper"
			line={<p data-slot="the-line">{t("agents.status.approvalRequired")}</p>}
		/>,
	);
const line = () => document.querySelector("[data-slot=the-line]");
const card = () => document.querySelector("[data-slot=work-agent-asks]");
const ended = () => document.querySelector("[data-slot=work-request-ended]");

/** Presses `name` once the card takes answers. */
async function press(name: string) {
	const button = screen.getByRole("button", { name });
	await waitFor(() => expect(button.getAttribute("aria-disabled")).toBeNull());
	fireEvent.click(button);
}

beforeEach(() => {
	useStore.setState({
		agents: [helper],
		agentActivity: {},
		sessionAgentRuntimeState: {},
	});
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	mocks.approve.mockReset();
	mocks.approve.mockResolvedValue({
		terminalEpoch: "epoch-1",
		attentionId: "attention-7",
	});
	mocks.pick.mockReset();
	mocks.pick.mockResolvedValue({
		terminalEpoch: "epoch-1",
		attentionId: "attention-8",
	});
	mocks.open.mockReset();
	mocks.chatSession.mockReset();
});

afterEach(() => {
	cleanup();
});

describe("WorkAgentAsks", () => {
	it("shows a terminal agent's approval as Chat's card in place of the line, and answers it as Chat does", async () => {
		runtime(asking, "blocked");
		shows();
		expect(
			screen.getByText(t("agents.nativeChat.approval.title", { tool: "Bash" })),
		).toBeTruthy();
		expect(screen.getByText("pnpm db:migrate")).toBeTruthy();
		// What the card leaves to the terminal is said beside its answers.
		expect(
			screen.getByText(t("agents.nativeChat.approval.unshown.other")),
		).toBeTruthy();
		// The card stands for the line that names the wait.
		expect(line()).toBeNull();

		await press(t("agents.chat.allow"));
		await waitFor(() =>
			expect(mocks.approve).toHaveBeenCalledWith(
				{
					agentId: "helper",
					backendProfileId: "local",
					expectedTerminalEpoch: "epoch-1",
				},
				"attention-7",
				"approve",
			),
		);
		// Answered: neither the card nor a line that still names the wait.
		await waitFor(() => expect(card()).toBeNull());
		expect(line()).toBeNull();

		// The agent took the answer up: the line says what it does now.
		runtime({ activity: "working" }, "working");
		expect(line()).toBeTruthy();
		expect(ended()).toBeNull();
	});

	it("drops the card without a word once the request is answered elsewhere", () => {
		runtime(asking, "blocked");
		shows();
		expect(card()).toBeTruthy();
		// The terminal, its Chat or the phone answered it: the Host moved on.
		runtime({ activity: "working" }, "working");
		expect(card()).toBeNull();
		expect(ended()).toBeNull();
		expect(line()).toBeTruthy();
	});

	it("closes a request that ended without an answer with one sentence", () => {
		runtime(asking, "blocked");
		shows();
		expect(card()).toBeTruthy();
		// A restart replaced the session that asked.
		runtime({ terminalEpoch: "epoch-2" });
		expect(card()).toBeNull();
		expect(ended()?.textContent).toBe(t("work.conversation.requestEnded"));
		expect(line()).toBeTruthy();
		// The next request takes its place.
		runtime(
			{ ...asking, terminalEpoch: "epoch-2", attentionId: "attention-9" },
			"blocked",
		);
		expect(ended()).toBeNull();
		expect(card()).toBeTruthy();
	});

	it("never calls a request ended while the runtime can't be seen", () => {
		runtime(asking, "blocked");
		shows();
		act(() => useStore.setState({ sessionAgentRuntimeState: {} }));
		expect(card()).toBeNull();
		expect(ended()).toBeNull();
	});

	it("leads to the terminal for a request only the terminal answers", () => {
		runtime(
			{
				...asking,
				approvalRequest: {
					toolName: "Bash",
					summary: "rm -f *",
					choices: [],
				},
			},
			"blocked",
		);
		shows();
		expect(
			screen.getByText(t("agents.nativeChat.approval.inTerminal")),
		).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("agents.chat.allow") })).toBeNull();
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.nativeChat.answer.openTerminal"),
			}),
		);
		expect(mocks.open).toHaveBeenCalledWith("helper", "Helper");
	});

	it("keeps today's line for a backend that does not say what the agent asks", () => {
		runtime({ ...asking, approvalRequest: undefined }, "blocked");
		shows();
		expect(card()).toBeNull();
		expect(line()).toBeTruthy();
	});

	it("answers a terminal agent's question with one of its options", async () => {
		runtime(
			{
				attention: "input_required",
				attentionId: "attention-8",
				questionRequest: {
					questions: [
						{
							question: "Which database?",
							options: [{ label: "Postgres" }, { label: "SQLite" }],
						},
					],
					dialogName: "question: Which database?",
				},
			},
			"input",
		);
		shows();
		fireEvent.click(screen.getByRole("radio", { name: "SQLite" }));
		await press(t("agents.chat.submitAnswer"));
		await waitFor(() =>
			expect(mocks.pick).toHaveBeenCalledWith(
				{
					agentId: "helper",
					backendProfileId: "local",
					expectedTerminalEpoch: "epoch-1",
				},
				"attention-8",
				"Which database?",
				"SQLite",
			),
		);
	});

	describe("for a Chat agent", () => {
		const chatty = agentFixture({
			id: "chatty",
			sessionId: "s-chatty",
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: "interaction-chatty",
			},
		});
		const permission: AgentPendingRequestV1 = {
			interactionSessionId: "interaction-chatty",
			runtime: { runtimeGeneration: "runtime-1", providerEpoch: "query-1" },
			request: {
				requestId: "request-1",
				kind: "permission",
				turnId: null,
				clientMessageId: "message-1",
				payload: { toolName: "Bash", input: { command: "pwd" } },
				createdAtMs: 1,
			},
		};
		const session = (
			pendingRequests: AgentPendingRequestV1[],
		): AgentChatSessionView => {
			const fixture = chatComposerSessionFixture("claude");
			return {
				...fixture,
				answerPending: vi.fn(async () => {}),
				page: { ...fixture.page!, pendingRequests },
			};
		};

		it("reads its session only while it waits on its person, and answers its request through it", async () => {
			const waiting = session([permission]);
			mocks.chatSession.mockReturnValue(waiting);
			act(() => useAgentAttention.setState({ displayStates: { chatty: "waiting" } }));
			const { rerender } = shows(chatty);
			expect(mocks.chatSession).not.toHaveBeenCalled();
			expect(line()).toBeTruthy();

			act(() => useAgentAttention.setState({ displayStates: { chatty: "blocked" } }));
			rerender(
				<WorkAgentAsks
					agent={chatty}
					title="Chatty"
					line={<p data-slot="the-line" />}
				/>,
			);
			expect(mocks.chatSession).toHaveBeenCalledWith("chatty", chatty.interactionProfile);
			expect(line()).toBeNull();
			await press(t("agents.chat.allow"));
			expect(waiting.answerPending).toHaveBeenCalledWith("request-1", {
				decision: "allow",
			});
		});

		it("says a request ended when a restart replaced the runtime that asked", () => {
			mocks.chatSession.mockReturnValue(session([permission]));
			act(() => useAgentAttention.setState({ displayStates: { chatty: "blocked" } }));
			const { rerender } = shows(chatty);
			expect(card()).toBeTruthy();
			const restarted = session([]);
			mocks.chatSession.mockReturnValue({
				...restarted,
				page: {
					...restarted.page!,
					binding: {
						...restarted.page!.binding,
						runtime: { runtimeGeneration: "runtime-2", providerEpoch: "query-2" },
					},
				},
			});
			act(() => useAgentAttention.setState({ displayStates: { chatty: "waiting" } }));
			rerender(
				<WorkAgentAsks
					agent={chatty}
					title="Chatty"
					line={<p data-slot="the-line" />}
				/>,
			);
			expect(card()).toBeNull();
			expect(ended()).toBeTruthy();
		});
	});
});
