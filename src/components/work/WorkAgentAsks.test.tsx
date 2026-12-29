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
import { remoteHmuxManagedBinding } from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";
import {
	agentFixture,
	managedAgentFixture,
	managedBindingFixture,
} from "@/test/agentFixtures";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { waitingReview } from "@/test/waitingReviewFixture";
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

describe("approvals on an SSH server", () => {
	const remote = (backendProfileId?: string) =>
		managedAgentFixture({
			...helper,
			provider: "claude",
			sessionKind: "ssh",
			runtimeBinding: {
				...remoteHmuxManagedBinding("s-helper", "workspace-1", "host", "bridge"),
				backendProfileId,
			},
		});

	it("sends an approval to the backend that holds the terminal", async () => {
		runtime(asking, "blocked");
		shows(remote("server"));
		await press(t("agents.chat.allow"));
		expect(mocks.approve).toHaveBeenCalledExactlyOnceWith(
			{
				agentId: "helper",
				backendProfileId: "server",
				expectedTerminalEpoch: "epoch-1",
			},
			"attention-7",
			"approve",
		);
		await waitFor(() => expect(card()).toBeNull());
	});

	function openTerminalOnly() {
		expect(screen.queryByRole("button", { name: t("agents.chat.allow") })).toBeNull();
		expect(screen.queryByRole("button", { name: t("agents.chat.deny") })).toBeNull();
		fireEvent.click(
			screen.getByRole("button", {
				name: t("agents.nativeChat.answer.openTerminal"),
			}),
		);
		expect(mocks.open).toHaveBeenCalledExactlyOnceWith("helper", "Helper");
	}

	it("shows the approval but only opens the terminal for a direct attachment", () => {
		runtime(asking, "blocked");
		shows(remote());
		expect(screen.getByText("pnpm db:migrate")).toBeTruthy();
		expect(screen.getByText(t("agents.nativeChat.approval.inTerminal"))).toBeTruthy();
		openTerminalOnly();
		expect(mocks.approve).not.toHaveBeenCalled();
	});

	it("does not offer a second decision when the receipt is lost", async () => {
		mocks.approve.mockRejectedValueOnce({
			code: "agent_runtime_native_answer_unconfirmed",
		});
		runtime(asking, "blocked");
		shows(remote("server"));
		await press(t("agents.chat.allow"));
		expect((await screen.findByRole("alert")).textContent).toContain(
			t("agents.nativeChat.answer.error.unconfirmed"),
		);
		openTerminalOnly();
		expect(mocks.approve).toHaveBeenCalledOnce();
	});
});

describe("WorkAgentAsks", () => {
	it("keeps the agent's own approval first when a review also waits", async () => {
		useAgentAttention.setState({ waitingReviews: [{ ...waitingReview, authorId: helper.id }] });
		runtime(asking, "blocked");
		shows();
		const own = screen.getByText("pnpm db:migrate");
		const review = screen.queryByText(/7ac412e/);
		if (review) expect(own.compareDocumentPosition(review) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
		await press(t("agents.chat.allow"));
		await waitFor(() => expect(screen.queryByText("pnpm db:migrate")).toBeNull());
		expect(screen.getByText(/7ac412e/)).toBeTruthy();
	});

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
	});

	it("drops the card once the request is answered elsewhere or ends, as Chat does", () => {
		for (const after of [
			// The terminal, its Chat or the phone answered it: the Host moved on.
			{ activity: "working" as const },
			// A restart replaced the session that asked.
			{ terminalEpoch: "epoch-2" },
		]) {
			runtime(asking, "blocked");
			const { unmount } = shows();
			expect(card()).toBeTruthy();
			runtime(after);
			expect(card()).toBeNull();
			expect(line()).toBeTruthy();
			unmount();
		}
	});

	it("keeps the line while the agent's work beside shows the card", () => {
		runtime(asking, "blocked");
		render(
			<WorkAgentAsks
				title="Helper"
				line={<p data-slot="the-line">{t("agents.status.approvalRequired")}</p>}
			/>,
		);
		expect(card()).toBeNull();
		expect(line()).toBeTruthy();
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

		it("shows and answers an unlisted headless Chat agent's approval and question from backend activity (#5195)", async () => {
			const waiting = session([permission]);
			mocks.chatSession.mockReturnValue(waiting);
			useStore.setState({
				agents: [],
				structuredAgentRuntimeTiers: {
					local: {
						headless: {
							agentId: "headless",
							interactionSessionId: "interaction-chatty",
							lifecycle: "running",
							activity: "working",
							attention: "none",
							timelineEpoch: "timeline-1",
							turnCompletedSequence: "0",
						},
					},
				},
			});
			const { rerender } = render(
				<WorkAgentAsks
					unlisted={{ profile: "local", agentId: "headless" }}
					title="Headless"
					line={<p data-slot="the-line">{t("agents.status.approvalRequired")}</p>}
				/>,
			);
			expect(mocks.chatSession).not.toHaveBeenCalled();
			expect(line()).toBeTruthy();

			act(() =>
				useStore.setState({
					structuredAgentRuntimeTiers: {
						local: {
							headless: {
								agentId: "headless",
								interactionSessionId: "interaction-chatty",
								lifecycle: "running",
								activity: "waiting",
								attention: "approval_required",
								attentionId: "request-1",
								timelineEpoch: "timeline-1",
								turnCompletedSequence: "0",
							},
						},
					},
				}),
			);
			expect(mocks.chatSession).toHaveBeenCalledWith("headless", {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: "interaction-chatty",
			});
			expect(line()).toBeNull();
			await press(t("agents.chat.allow"));
			expect(waiting.answerPending).toHaveBeenCalledWith("request-1", {
				decision: "allow",
			});

			// Falls back to the waiting line when the session has not loaded pending requests yet.
			mocks.chatSession.mockReturnValue(session([]));
			rerender(
				<WorkAgentAsks
					unlisted={{ profile: "local", agentId: "headless" }}
					title="Headless"
					line={<p data-slot="the-line">{t("agents.status.approvalRequired")}</p>}
				/>,
			);
			expect(card()).toBeNull();
			expect(line()).toBeTruthy();

			// Handles question (`input_required`) requests through the same session and card.
			const question: AgentPendingRequestV1 = {
				interactionSessionId: "interaction-chatty",
				runtime: { runtimeGeneration: "runtime-1", providerEpoch: "query-1" },
				request: {
					requestId: "request-q",
					kind: "question",
					turnId: null,
					clientMessageId: "message-2",
					payload: {
						input: {
							questions: [
								{
									header: "Database",
									question: "Which database?",
									options: [{ label: "Postgres" }, { label: "SQLite" }],
								},
							],
						},
					},
					createdAtMs: 2,
				},
			};
			const askingQuestion = session([question]);
			mocks.chatSession.mockReturnValue(askingQuestion);
			act(() =>
				useStore.setState({
					structuredAgentRuntimeTiers: {
						local: {
							headless: {
								agentId: "headless",
								interactionSessionId: "interaction-chatty",
								lifecycle: "running",
								activity: "waiting",
								attention: "input_required",
								attentionId: "request-q",
								timelineEpoch: "timeline-1",
								turnCompletedSequence: "0",
							},
						},
					},
				}),
			);
			expect(line()).toBeNull();
			fireEvent.click(screen.getByRole("radio", { name: "SQLite" }));
			await press(t("agents.chat.submitAnswer"));
			expect(askingQuestion.answerPending).toHaveBeenCalledWith("request-q", {
				answers: { "Which database?": "SQLite" },
			});

			// A listed `agent` takes precedence over `unlisted`.
			mocks.chatSession.mockClear();
			act(() => useAgentAttention.setState({ displayStates: { chatty: "waiting" } }));
			rerender(
				<WorkAgentAsks
					agent={chatty}
					unlisted={{ profile: "local", agentId: "headless" }}
					title="Chatty"
					line={<p data-slot="the-line">{t("agents.status.approvalRequired")}</p>}
				/>,
			);
			expect(mocks.chatSession).not.toHaveBeenCalled();
			expect(line()).toBeTruthy();

			// Drops the session once the agent moves on or exits.
			mocks.chatSession.mockClear();
			rerender(
				<WorkAgentAsks
					unlisted={{ profile: "local", agentId: "headless" }}
					title="Headless"
					line={<p data-slot="the-line">{t("agents.status.approvalRequired")}</p>}
				/>,
			);
			act(() =>
				useStore.setState({
					structuredAgentRuntimeTiers: {
						local: {
							headless: {
								agentId: "headless",
								interactionSessionId: "interaction-chatty",
								lifecycle: "exited",
								activity: "waiting",
								attention: "none",
								timelineEpoch: "timeline-1",
								turnCompletedSequence: "0",
							},
						},
					},
				}),
			);
			expect(card()).toBeNull();
			expect(line()).toBeTruthy();
		});
	});
});
