// @vitest-environment jsdom
// The side panel's Work tab keeps the card of a question pinned while its
// answers are on their way and after (#2359), with one card on the tab.

import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { useResumeFromPreference } from "@/lib/agents/terminalLaunchPresentation";
import { useNativeAgentQuestionAnswering } from "@/lib/agents/chat/nativeAgentQuestionAnswering";
import type { AgentQuestionRequest } from "@/lib/agents/questionRequest";
import { t } from "@/lib/i18n";
import * as inspection from "@/lib/hmux/identity/exactHmuxSessionInspection";
import * as profiles from "@/lib/ipc/dureBackendProfiles";
import { remoteHmuxManagedBinding } from "@/lib/terminal/terminalBinding";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { testDureBackendProfile, testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { useStore } from "@/store";
import { hmuxSessionMetadataFixture, hmuxSessionSummaryFixture, managedAgentFixture, managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";

const mocks = vi.hoisted(() => ({ answers: vi.fn(), hidden: vi.fn() }));
vi.mock("@/lib/ipc/dureAgentNativeInput", () => ({
	answerNativeAgentQuestion: (...args: unknown[]) => mocks.answers(...args),
	answerNativeAgentQuestions: (...args: unknown[]) => mocks.answers(...args),
}));
vi.mock("@/components/work/WorkBackgroundWork", () => ({
	WorkBackgroundWork: () => null,
}));
vi.mock("@/components/work/WorkConversation", () => ({
	WorkConversation: (props: { hideRequestCards?: boolean }) => {
		mocks.hidden(props.hideRequestCards);
		return null;
	},
}));

import { WorkSideWork } from "@/components/work/WorkSideWork";

const agent = managedAgentFixture({
	id: "helper",
	sessionId: "s-helper",
	provider: "claude",
	conversationId: "conversation-1",
	runtimeBinding: managedBindingFixture({
		sessionId: "s-helper",
		conversationIdentity: {
			...stopFenceFixture({ terminalEpoch: "epoch-1" }),
			schemaVersion: 1,
			sessionId: "s-helper",
			workspaceId: "workspace-1",
			revision: "1",
			observedThroughOutputSeq: "1",
			source: "provider_event",
			providerId: "claude",
			conversationId: "conversation-1",
		},
	}),
});
const questions = [
	{ question: "Which database?", options: [{ label: "SQLite" }] },
	{ question: "Why?", options: [], otherAnswer: true },
] as const;

function hostSays(
	questionRequest: AgentQuestionRequest | "resume_choice" | undefined,
	attentionId = "attention-8",
) {
	const request = questionRequest === "resume_choice"
		? { inputReason: questionRequest } as const
		: { questionRequest };
	act(() =>
		useStore.setState({
			sessionAgentRuntimeState: {
				"s-helper": {
					terminalEpoch: "epoch-1",
					revision: "1",
					observedThroughOutputSeq: "1",
					lifecycle: "running",
					activity: "waiting",
					attention: questionRequest ? "input_required" : "none",
					source: "provider_event",
					...(questionRequest ? { attentionId, ...request } : {}),
				},
			},
		}),
	);
}
const card = () => document.querySelector("[data-slot=work-side-attention-card]");

beforeEach(() => {
	vi.useFakeTimers();
	useStore.setState({
		agents: [agent], sessionAgentRuntimeState: {},
		hmuxSessionMetadata: hmuxSessionMetadataFixture({
			sessionId: agent.sessionId, terminalEpoch: "epoch-1", capabilities: ["terminal_resume_full_v1"],
		}),
	});
	useAgentAttention.setState({ displayStates: { helper: "input" } });
	useNativeAgentQuestionAnswering.setState({ byAgent: new Map() });
	mocks.answers.mockReset().mockResolvedValue({});
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
	vi.restoreAllMocks();
	useStore.setState({ agentRuntimeLaunchPresentation: {} });
	useBackendCompatibilityStore.setState({ profiles: [] });
});

it("keeps the card in its place until the question is over", async () => {
	hostSays({ questions, takesAnswers: true });
	render(<WorkSideWork agent={agent} nativeView="conversation" onSelectNativeView={() => {}} />);
	fireEvent.click(screen.getByLabelText("SQLite"));
	fireEvent.change(screen.getByRole("textbox"), { target: { value: "Small" } });
	await act(() => vi.advanceTimersByTimeAsync(500));
	fireEvent.click(screen.getByRole("button", { name: t("agents.chat.submitAnswer") }));
	hostSays({ questions });
	await act(() => vi.advanceTimersByTimeAsync(0));
	expect(card()?.textContent).toContain(t("agents.nativeChat.question.sent"));
	await act(() => vi.advanceTimersByTimeAsync(5_000));
	expect(card()?.textContent).toContain(t("agents.nativeChat.question.notTaken"));
	// The conversation under it never shows a second one.
	expect(mocks.hidden.mock.lastCall).toEqual([true]);
	hostSays(undefined);
	expect(card()).toBeNull();
	expect(mocks.hidden.mock.lastCall).toEqual([false]);
});

it("pins the approval over an SSH terminal only when Work can answer it", () => {
	const remote = (backendProfileId?: string) => managedAgentFixture({
		...agent,
		sessionKind: "ssh",
		runtimeBinding: {
			...remoteHmuxManagedBinding("s-helper", "workspace-1", "host", "bridge"),
			backendProfileId,
		},
	});
	useAgentAttention.setState({ displayStates: { helper: "blocked" } });
	useStore.setState({
		sessionAgentRuntimeState: {
			"s-helper": {
				terminalEpoch: "epoch-1",
				revision: "1",
				observedThroughOutputSeq: "1",
				lifecycle: "running",
				activity: "waiting",
				attention: "approval_required",
				attentionId: "attention-7",
				source: "provider_event",
				approvalRequest: {
					toolName: "Bash",
					summary: "pnpm db:migrate",
					choices: ["approve", "deny"],
					dialogName: "approve Bash",
				},
			},
		},
	});
	const server = remote("server");
	const { rerender } = render(
		<WorkSideWork agent={server} nativeView="conversation" onSelectNativeView={() => {}} />,
	);
	expect(screen.getByRole("button", { name: t("agents.chat.allow") })).toBeTruthy();
	expect(mocks.hidden.mock.lastCall).toEqual([true]);

	rerender(<WorkSideWork agent={server} nativeView="terminal" onSelectNativeView={() => {}} />);
	expect(card()).toBeNull();

	rerender(<WorkSideWork agent={remote()} nativeView="conversation" onSelectNativeView={() => {}} />);
	expect(card()).toBeNull();
	expect(mocks.hidden.mock.lastCall).toEqual([false]);
});

it("leaves an older Host on the summary key even with a current backend", () => {
	useBackendCompatibilityStore.setState({ profiles: [testDureBackendProfile("local", "local", {
		offersResumeChoice: true, remembersResumeChoice: true,
	})] });
	useStore.setState({ hmuxSessionMetadata: hmuxSessionMetadataFixture({
		sessionId: agent.sessionId, terminalEpoch: "epoch-1", capabilities: [],
	}) });
	hostSays("resume_choice");
	render(<WorkSideWork agent={agent} nativeView="conversation" onSelectNativeView={() => {}} />);
	expect(screen.getByRole("button", { name: t("agents.resumeChoice.summary") })).toBeTruthy();
	expect(screen.queryByRole("button", { name: t("agents.resumeChoice.full") })).toBeNull();
	expect(screen.queryByRole("checkbox")).toBeNull();
});

it("ignores full support reported by another terminal generation", async () => {
	const inspect = vi.spyOn(inspection, "inspectHmuxSessionExact").mockResolvedValue(hmuxSessionSummaryFixture({
		sessionId: agent.sessionId, terminalEpoch: "earlier", capabilities: ["terminal_resume_full_v1"],
	}));
	useBackendCompatibilityStore.setState({ profiles: [testDureBackendProfile("local", "local", { offersResumeChoice: true })] });
	useStore.setState({ hmuxSessionMetadata: {} });
	hostSays("resume_choice");
	render(<WorkSideWork agent={agent} nativeView="conversation" onSelectNativeView={() => {}} />);
	await act(() => vi.advanceTimersByTimeAsync(500));
	expect(inspect).toHaveBeenCalledExactlyOnceWith({ sessionId: agent.sessionId, workspaceId: "workspace-1" });
	expect(screen.queryByRole("button", { name: t("agents.resumeChoice.full") })).toBeNull();
});

it("offers both choices in a detached window and keeps the opt-in off", async () => {
	const lookup = vi.spyOn(profiles, "listDureBackendProfiles").mockResolvedValue([
		testDureBackendProfile("local", "local", { offersResumeChoice: true, remembersResumeChoice: true }),
	]);
	hostSays("resume_choice");
	render(<WorkSideWork agent={agent} nativeView="conversation" onSelectNativeView={() => {}} />);
	await act(() => vi.advanceTimersByTimeAsync(500));
	expect(lookup).toHaveBeenCalledOnce();
	expect(screen.getByRole("button", { name: t("agents.resumeChoice.full") })).toBeTruthy();
	expect(screen.getByRole<HTMLInputElement>("checkbox").checked).toBe(false);
	expect(useBackendCompatibilityStore.getState().profiles).toEqual([]);
});

it("keeps the automatic resume line gone after the next turn even without a new projection", () => {
	hostSays("resume_choice");
	useStore.setState({ agentRuntimeLaunchPresentation: { [agent.id]: {
		ownerKey: agentRuntimePresentationOwnerKey(agent),
		routeAuthority: testDureBackendRouteAuthority("desk", "gen-1"),
		selectionRevision: 1,
		launchSelection: { model: null, effort: null, permissionMode: "default" },
		resumeFromPreference: "full",
	} } });
	const { result } = renderHook(() => useResumeFromPreference(agent));
	expect(result.current).toBeUndefined();
	hostSays(undefined);
	expect(result.current).toBe("full");
	const idle = useStore.getState().sessionAgentRuntimeState[agent.sessionId];
	act(() => useStore.setState({
		sessionAgentRuntimeState: { [agent.sessionId]: { ...idle, activity: "working", revision: "2" } },
	}));
	expect(result.current).toBeUndefined();
	hostSays(undefined);
	expect(result.current).toBeUndefined();
});

it("leaves a resume choice to the person and opens the terminal on refusal", async () => {
	hostSays("resume_choice");
	const select = vi.fn();
	render(<WorkSideWork agent={agent} nativeView="conversation" onSelectNativeView={select} />);
	expect(mocks.answers).not.toHaveBeenCalled();
	mocks.answers.mockRejectedValueOnce({ code: "agent_runtime_native_answer_changed" });
	await act(() => vi.advanceTimersByTimeAsync(500));
	const summary = screen.getByRole("button", { name: t("agents.resumeChoice.summary") });
	await act(async () => fireEvent.click(summary));
	expect(mocks.answers).toHaveBeenCalledExactlyOnceWith(
		expect.objectContaining({ agentId: agent.id, expectedTerminalEpoch: "epoch-1" }),
		"attention-8", "Resume this long conversation?", "Resume from summary",
	);
	expect(select).toHaveBeenCalledWith("terminal");
	hostSays(undefined);
	expect(card()).toBeNull();
});

it("opens the resume menu in its terminal without answering", () => {
	hostSays("resume_choice");
	const select = vi.fn();
	render(<WorkSideWork agent={agent} nativeView="conversation" onSelectNativeView={select} />);
	fireEvent.click(screen.getByRole("button", { name: t("agents.resumeChoice.terminal") }));
	expect(select).toHaveBeenCalledWith("terminal");
	expect(mocks.answers).not.toHaveBeenCalled();
});

it("does not carry a press across two resume choices or accept a held Enter", async () => {
	hostSays("resume_choice");
	render(<WorkSideWork agent={agent} nativeView="conversation" onSelectNativeView={() => {}} />);
	const summary = () => screen.getByRole("button", { name: t("agents.resumeChoice.summary") });
	await act(() => vi.advanceTimersByTimeAsync(500));
	fireEvent.pointerDown(summary());
	hostSays("resume_choice", "another-menu");
	await act(() => vi.advanceTimersByTimeAsync(500));
	fireEvent.click(summary(), { detail: 1 });
	expect(mocks.answers).not.toHaveBeenCalled();
	expect(fireEvent.keyDown(summary(), { key: "Enter", repeat: true })).toBe(false);
	fireEvent.pointerDown(summary());
	await act(async () => fireEvent.click(summary(), { detail: 1 }));
	expect(mocks.answers).toHaveBeenCalledExactlyOnceWith(
		expect.anything(), "another-menu", "Resume this long conversation?", "Resume from summary",
	);
	expect(card()).toBeNull();
});

it("keeps a delayed refusal from opening a terminal after leaving the card", async () => {
	hostSays("resume_choice");
	const select = vi.fn();
	const { unmount } = render(<WorkSideWork agent={agent} nativeView="conversation" onSelectNativeView={select} />);
	let refuse!: () => void;
	mocks.answers.mockReturnValueOnce(new Promise<void>((_, reject) => {
		refuse = () => reject({ code: "agent_runtime_native_answer_changed" });
	}));
	await act(() => vi.advanceTimersByTimeAsync(500));
	fireEvent.click(screen.getByRole("button", { name: t("agents.resumeChoice.summary") }));
	expect(mocks.answers).toHaveBeenCalledOnce();
	unmount();
	await act(async () => refuse());
	expect(select).not.toHaveBeenCalled();
});

it("shows an unconfirmed resume answer without offering a second press", async () => {
	hostSays("resume_choice");
	const select = vi.fn();
	render(<WorkSideWork agent={agent} nativeView="conversation" onSelectNativeView={select} />);
	mocks.answers.mockRejectedValueOnce({ code: "backend_request_deadline_exceeded" });
	await act(() => vi.advanceTimersByTimeAsync(500));
	const summary = { name: t("agents.resumeChoice.summary") };
	await act(async () => fireEvent.click(screen.getByRole("button", summary)));
	expect(screen.getByRole("alert").textContent).toContain(t("agents.nativeChat.answer.error.unconfirmed"));
	expect(screen.queryByRole("button", summary)).toBeNull();
	expect(select).not.toHaveBeenCalled();
	fireEvent.click(screen.getByRole("button", { name: t("agents.resumeChoice.terminal") }));
	expect(select).toHaveBeenCalledWith("terminal");
	expect(mocks.answers).toHaveBeenCalledOnce();
});

it.each([
	["full", false, "Resume full session as-is"],
	["full", true, "Always resume full session as-is"],
	["summary", true, "Always resume from summary"],
] as const)("answers %s with every time %s only after a press", async (choice, always, option) => {
	useBackendCompatibilityStore.setState({ profiles: [testDureBackendProfile("local", "local", { offersResumeChoice: true, remembersResumeChoice: true })] });
	hostSays("resume_choice");
	render(<WorkSideWork agent={agent} nativeView="conversation" onSelectNativeView={() => {}} />);
	await act(() => vi.advanceTimersByTimeAsync(500));
	const remember = screen.getByRole<HTMLInputElement>("checkbox");
	expect(remember.checked).toBe(false);
	if (always) fireEvent.click(remember);
	expect(mocks.answers).not.toHaveBeenCalled();
	const button = screen.getByRole("button", { name: t(`agents.resumeChoice.${choice}`) });
	await act(async () => fireEvent.click(button));
	expect(mocks.answers).toHaveBeenCalledExactlyOnceWith(
		expect.objectContaining({ agentId: agent.id, expectedTerminalEpoch: "epoch-1" }),
		"attention-8", "Resume this long conversation?", option,
		...(always ? [{ rememberResume: true }] : []),
	);
	expect(card()).toBeNull();
});

it("leaves full resume to the terminal on an older backend and resets opt-in for a new menu", async () => {
	useBackendCompatibilityStore.setState({ profiles: [testDureBackendProfile("local", "local", {
		missingCapabilities: ["agent_runtime.resume_choice.v1"],
	})] });
	hostSays("resume_choice");
	render(<WorkSideWork agent={agent} nativeView="conversation" onSelectNativeView={() => {}} />);
	expect(screen.queryByRole("button", { name: t("agents.resumeChoice.full") })).toBeNull();
	expect(screen.queryByRole("checkbox")).toBeNull();
	act(() => useBackendCompatibilityStore.setState({ profiles: [testDureBackendProfile("local", "local", { offersResumeChoice: true, remembersResumeChoice: true })] }));
	await act(() => vi.advanceTimersByTimeAsync(500));
	const check = () => screen.getByRole<HTMLInputElement>("checkbox");
	fireEvent.click(check());
	expect(check().checked).toBe(true);
	hostSays("resume_choice", "another-menu");
	expect(check().checked).toBe(false);
	expect(mocks.answers).not.toHaveBeenCalled();
});
