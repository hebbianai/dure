// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AgentWaitBar } from "@/components/team/TeamAgentNow";
import { WorkAgentAsks } from "@/components/work/WorkAgentAsks";
import { useWorkAttentionRouting } from "@/components/work/useWorkSideWork";
import { useWorkAccountSwitch } from "@/components/work/useWorkAccountSwitch";
import { WorkConversationArea } from "@/components/work/WorkConversationArea";
import { AccountSwitchFailure } from "@/lib/agents/accountSwitchFailure";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { presentActionError } from "@/lib/agents/chat/actionErrorPresentation";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { chatSignInLabel } from "@/lib/agents/chat/chatSignIn";
import { presentTurnFailure, type TurnFailureReason } from "@/lib/agents/chat/turnFailureReason";
import type { TerminalTurnFailure } from "@/lib/agents/terminalTurnFailure";
import { usageLimitHandoffState } from "@/lib/agents/usageLimitHandoffState";
import { currentLang, t } from "@/lib/i18n";
import { noticeText } from "@/lib/team/teamNotices";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import { useStore } from "@/store";
import type { Agent } from "@/types";
import { agentFixture, managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { agentLaunchSelectionFixture } from "@/test/agentLaunchSelectionFixture";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";

const calls = vi.hoisted(() => ({
	session: vi.fn<() => unknown>(),
	place: vi.fn(async () => true),
	move: vi.fn<AccountMove>(),
	logins: vi.fn<(profileId?: string) => unknown>(),
	launch: vi.fn<() => unknown>(),
	tell: vi.fn<typeof import("@/lib/work/writeFirst").writeFirst>(),
}));
vi.mock("@/lib/work/writeFirst", () => ({ writeFirst: calls.tell }));
vi.mock("@/components/work/useWorkLaunchSelection", () => ({
	useWorkLaunchSelection: () => ({ launch: calls.launch(), busy: false }),
}));
vi.mock("@/lib/agents/backendLoginRegistry", async (original) => ({
	...(await original<typeof import("@/lib/agents/backendLoginRegistry")>()),
	useBackendLogins: (profileId?: string) => calls.logins(profileId),
}));
vi.mock("@/lib/agents/agentCredentialPort", () => ({
	agentCredentialPort: () => ({ switch: calls.move, applyPending: vi.fn(), cancelPending: vi.fn() }),
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	usageRecent: vi.fn(async () => ({ claudeLogins: usage, codexLogins: [], codexAccounts: [], claude: {}, codex: {} })),
}));
vi.mock("@/components/agents/chat/useAgentChatSession", () => ({ useAgentChatSession: () => calls.session() }));
vi.mock("@/components/work/useWorkSignInBesideSide", () => ({ useWorkSignInBesideSide: () => ({ open: calls.place }) }));
vi.mock("@/components/work/WorkSignInPanel", () => ({ WorkSignInPanel: () => null }));

type AccountMove = ReturnType<typeof import("@/lib/agents/agentCredentialPort").agentCredentialPort>["switch"];

const unread = { registry: undefined, loading: false, failed: false, observing: false, retry: () => {} };

/** What this computer read of its Claude accounts. */
let usage: unknown[] = [];
const read = (credentialId: string, usedPercent: number) => ({
	credentialId,
	usage: {
		capturedAtMs: Date.now(),
		source: "check",
		fiveHour: { usedPercent, resetsAtMs: null },
		weekly: { usedPercent, resetsAtMs: null },
	},
});

const agent = agentFixture({
	id: "chatty",
	provider: "claude",
	projectId: "p-api",
	sessionId: "s-chatty",
	credentialId: "acc-team",
	interactionProfile: {
		schemaVersion: 1,
		kind: "structured_protocol",
		backendProfileId: "local",
		interactionSessionId: "interaction-chatty",
	},
});

const openWork = vi.fn();
const resend = vi.fn(async () => {});

/** The conversation of a live Chat agent whose last turn failed, for
 * `reason` where its session holds one. */
function failed(reason?: TurnFailureReason, session: Partial<AgentChatSessionView> = {}, shown = agent, workBeside = false, createdAtMs = 5) {
	const fixture = chatComposerSessionFixture("claude");
	const latestFailure = reason
		? { itemId: "failed-1", createdAtMs, reason, userInput: "Review the login" }
		: null;
	calls.session.mockReturnValue({
		...fixture,
		page: fixture.page && { ...fixture.page, latestFailure },
		resendFailedTurn: resend,
		sendUnconfirmedAgain: vi.fn(async () => {}),
		...session,
	});
	useAgentAttention.setState({ displayStates: { chatty: "error" } });
	return render(
		<WorkConversationArea rowKey="row" sideOpen={workBeside} openWork={workBeside ? undefined : openWork}>
			<WorkAgentAsks agent={shown} line={<p>the line</p>} />
		</WorkConversationArea>,
	);
}
/** The session after the provider lost the connection in the failed turn. */
function lostConnection(fixture: AgentChatSessionView) {
	const row = fixture.page?.rows[0];
	if (!fixture.page || !row) throw new Error("the fixture has a row");
	const item = { ...row.item, clientMessageId: "message-1" };
	const cause = { type: "provider_evidence" as const, namespace: "dure", kind: "turn_failure_cause", value: { error: "server_error", status: null } };
	return {
		page: {
			...fixture.page,
			latestFailure: { itemId: "failed-1", createdAtMs: 5, reason: "provider_error" as const, userInput: "Review the login" },
			rows: [
				{ ...row, item: { ...item, itemId: "cause", body: cause } },
				{ ...row, item: { ...item, itemId: "failed-1" } },
			],
		},
	};
}
const press = (name: string) => act(async () => void fireEvent.click(screen.getByRole("button", { name })));

beforeEach(() => {
	calls.logins.mockReturnValue(unread);
	useStore.setState({
		projects: [{ id: "p-api", name: "api", path: "/app", kind: "local" }] as never,
		agents: [agent],
		accounts: [{ id: "acc-team", provider: "claude", name: "Team", dir: "/accounts/claude-team" }],
	});
});
afterEach(() => {
	cleanup();
	useStore.setState({ projects: [], agents: [], accounts: [], sshHosts: [], sessionAgentRuntimeState: {}, sessionAgentRuntimeObservers: {} });
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	useWorkSideStore.setState({ byRow: new Map() });
	usage = [];
	vi.clearAllMocks();
});

it("says every reason the pane knows in the pane's sentence, and always leads to the work", async () => {
	for (const reason of [
		"usage_limit",
		"rate_limit",
		"authentication_failed",
		"context_window_exceeded",
		"provider_error",
		"runtime_replaced",
	] as const) {
		failed(reason);
		expect(screen.getByRole("status").textContent).toContain(t(presentTurnFailure(reason).copy));
		expect(screen.queryByText("the line")).toBeNull();
		await press(t("work.conversation.showWork"));
		expect(openWork).toHaveBeenLastCalledWith("error");
		cleanup();
	}
});

it("signs the agent's login in again beside the conversation, on this computer and on a server", async () => {
	failed("authentication_failed");
	await press(t("agents.chat.recovery.signInTo", { account: "Team" }));
	expect(calls.place).toHaveBeenCalledOnce();
	cleanup();

	useStore.setState({
		projects: [{ id: "p-api", name: "api", path: "/app", kind: "ssh", sshHostId: "h-1" }] as never,
		sshHosts: [{ id: "h-1", name: "build-box", host: "build-box", user: "me", port: 22 }] as never,
	});
	failed("authentication_failed", {}, { ...agent, credentialId: undefined });
	await press(chatSignInLabel("claude", undefined, "build-box"));
	expect(calls.place).toHaveBeenCalledTimes(2);
});

it("opens the account switch in About for a login at its limit", async () => {
	failed("usage_limit");
	await press(t("agents.chat.recovery.chooseAccount"));
	expect(useWorkSideStore.getState().byRow.get("row")).toMatchObject({ open: true, tab: "about" });
});

it("sends the message again after a lost connection, as the pane does", async () => {
	failed("provider_error", lostConnection(chatComposerSessionFixture("claude")));
	expect(screen.getByRole("status").textContent).toContain(t("agents.chat.turnFailure.connectionLost"));
	await press(t("common.retry"));
	expect(resend).toHaveBeenCalledOnce();
});

it("keeps its buttons while the agent's work shows beside, without the way to that work", () => {
	const names = () => screen.getAllByRole("button").map((button) => button.textContent);
	const ways = [t("agents.chat.recovery.signInTo", { account: "Team" }), t("agents.chat.recovery.chooseAccount")];
	failed("authentication_failed");
	expect(names()).toEqual([...ways, t("work.conversation.showWork")]);
	cleanup();
	failed("authentication_failed", {}, agent, true);
	expect(names()).toEqual(ways);
});

/** Another account of this computer, beside the agent's own at its limit. */
function anotherAccount(usedPercent = 20) {
	useStore.setState({
		accounts: [
			{ id: "acc-team", provider: "claude", name: "Team", dir: "/accounts/claude-team" },
			{ id: "acc-spare", provider: "claude", name: "Spare", dir: "/accounts/claude-spare" },
		],
	});
	usage = [read("acc-team", 100), read("acc-spare", usedPercent)];
}
const toSpare = t("agents.chat.recovery.switchTo", { name: "Spare" });

it.each([
	{ beside: false, failedAtMs: 1_001 },
	{ beside: true, failedAtMs: 1_002 },
])("switches to the account with room in one press, with the work beside: $beside", async ({ beside, failedAtMs }) => {
	let finish = (_: Awaited<ReturnType<AccountMove>>) => {};
	calls.move.mockReturnValue(new Promise((resolve) => { finish = resolve; }));
	anotherAccount();
	failed("usage_limit", {}, agent, beside, failedAtMs);
	await screen.findByRole("button", { name: toSpare });
	await press(toSpare);
	expect(calls.move).toHaveBeenCalledExactlyOnceWith("acc-spare");
	// It says so, and offers no second change.
	expect(screen.getByText(t("agents.row.switchingAccount"))).toBeTruthy();
	expect(screen.queryByRole("button", { name: toSpare })).toBeNull();
	expect(useWorkSideStore.getState().byRow.get("row")).toBeUndefined();
	// The pane answers the same failure no second time.
	expect(usageLimitHandoffState.read("chatty", failedAtMs)?.result.kind).toBe("pending");
	await act(async () => finish({ kind: "completed", conversationId: "thread", runtime: { continuesTurnStoppedBy: "usage_limit" } } as never));
	expect(usageLimitHandoffState.read("chatty", failedAtMs)?.result).toEqual({ kind: "completed", continues: true });
});

it("switches an agent on a server to an account of that server", async () => {
	calls.move.mockReturnValue(new Promise(() => {}));
	useStore.setState({
		projects: [{ id: "p-api", name: "api", path: "/app", kind: "ssh", sshHostId: "h-1" }] as never,
		sshHosts: [{ id: "h-1", name: "build-box", host: "build-box", user: "me", port: 22 }] as never,
	});
	anotherAccount();
	calls.logins.mockImplementation((profileId) => profileId !== "build-box" ? unread : {
		...unread,
		registry: {
			profiles: ["acc-team", "claude-server"].map((referenceId) => ({
				schemaVersion: 1, providerId: "claude", referenceId, credentialGeneration: `generation-${referenceId}`,
			})),
			policy: null,
			logins: new Map(),
		},
	});
	failed("usage_limit", {}, { ...agent, interactionProfile: { ...agent.interactionProfile, backendProfileId: "build-box" } as never }, true, 1_003);
	const button = await screen.findByRole("button", { name: t("agents.chat.recovery.switchTo", { name: "server" }) });
	expect(screen.queryByRole("button", { name: toSpare })).toBeNull();
	await act(async () => void fireEvent.click(button));
	expect(calls.move).toHaveBeenCalledExactlyOnceWith("claude-server");
});

it("leaves the choice to the account menu where no other account has room", async () => {
	anotherAccount(100);
	failed("usage_limit", {}, agent, true, 1_004);
	await act(async () => {});
	expect(screen.queryByRole("button", { name: toSpare })).toBeNull();
	await press(t("agents.chat.recovery.chooseAccount"));
	expect(useWorkSideStore.getState().byRow.get("row")).toMatchObject({ open: true, tab: "about" });
});

it("says why a press didn't move the agent, and leaves the choice to the account menu", async () => {
	calls.move.mockRejectedValue(new Error("the new account's folder is locked"));
	anotherAccount();
	failed("usage_limit", {}, agent, true, 1_005);
	await screen.findByRole("button", { name: toSpare });
	await press(toSpare);
	expect(await screen.findByText("the new account's folder is locked")).toBeTruthy();
	expect(screen.queryByRole("button", { name: toSpare })).toBeNull();
	expect(screen.getByRole("button", { name: t("agents.chat.recovery.chooseAccount") })).toBeTruthy();
});

it("offers nothing more while the agent's pane answers the same failure, until that fails", async () => {
	anotherAccount();
	failed("usage_limit", {}, agent, true, 1_006);
	await screen.findByRole("button", { name: toSpare });
	const attempt = usageLimitHandoffState.begin("chatty", 1_006);
	if (!attempt) throw new Error("nothing answered this failure before");
	await act(async () => {});
	expect(screen.getByText(t("agents.row.switchingAccount"))).toBeTruthy();
	expect(screen.queryAllByRole("button")).toEqual([]);
	act(() => usageLimitHandoffState.settle(attempt, { kind: "failed", error: "refused" }));
	expect(screen.getByText("refused")).toBeTruthy();
	expect(screen.getByRole("button", { name: t("agents.chat.recovery.chooseAccount") })).toBeTruthy();
});

it("says that the switch waits for the agent's rest, and keeps the way to the account menu", async () => {
	calls.move.mockResolvedValue({ kind: "scheduled", conversationId: "thread" });
	anotherAccount();
	const view = failed("usage_limit", {}, agent, true, 1_007);
	await screen.findByRole("button", { name: toSpare });
	await press(toSpare);
	const waits = { ...agent, atRest: { changeId: "change-1", choice: { account: { id: "acc-spare" } } } as never };
	view.unmount();
	failed("usage_limit", {}, waits, true, 1_007);
	expect(screen.getByText(t("agents.account.switchAfterTurn", { name: "Spare" }))).toBeTruthy();
	expect(screen.queryByText(t("agents.row.switchingAccount"))).toBeNull();
	expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual([t("agents.chat.recovery.chooseAccount")]);
});

it("offers the same press again after its person answered no to a busy agent's question", async () => {
	calls.move.mockRejectedValue(new DureAgentRuntimeSourceActiveError(
		new DureBackendRequestError("agent_runtime_source_busy", "source busy", { kind: "operation", disposition: "retry_same" }), 7,
	));
	anotherAccount();
	failed("usage_limit", {}, agent, true, 1_008);
	await screen.findByRole("button", { name: toSpare });
	await press(toSpare);
	expect(usageLimitHandoffState.read("chatty", 1_008)).toBeUndefined();
	expect(screen.queryByRole("button", { name: toSpare })).toBeNull();
	await press(t("common.cancel"));
	expect(screen.getByRole("button", { name: toSpare })).toBeTruthy();
	// A stop they confirmed that is refused again is a press that failed.
	await press(toSpare);
	await press(t("agents.runtime.discardSourceAction"));
	expect(calls.move).toHaveBeenLastCalledWith("acc-spare", { stopAtRevision: 7 });
	expect(usageLimitHandoffState.read("chatty", 1_008)?.result.kind).toBe("failed");
});

it("keeps the same press beside the account menu after a reason that may pass", async () => {
	calls.move.mockRejectedValueOnce(new DureBackendRequestError("backend_transport_timeout", "The server took too long", { kind: "operation", disposition: "retry_same" }));
	anotherAccount();
	failed("usage_limit", {}, agent, true, 10_085);
	await screen.findByRole("button", { name: toSpare });
	await press(toSpare);
	expect(screen.getByText("The server took too long")).toBeTruthy();
	expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual([toSpare, t("agents.chat.recovery.chooseAccount")]);
	calls.move.mockReturnValue(new Promise(() => {}));
	await press(toSpare);
	expect(calls.move).toHaveBeenCalledTimes(2);
	expect(screen.getByText(t("agents.row.switchingAccount"))).toBeTruthy();
});

it("leaves the menu alone after the new account itself can't be used", async () => {
	calls.move.mockRejectedValue(new AccountSwitchFailure("account_switch_target_signed_out", "Spare is signed out.", new DureBackendRequestError("x", "x", { kind: "operation", disposition: "retry_same" })));
	anotherAccount();
	failed("usage_limit", {}, agent, true, 10_086);
	await screen.findByRole("button", { name: toSpare });
	await press(toSpare);
	expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual([t("agents.chat.recovery.chooseAccount")]);
});

it("drops an old press's reason once the account menu's switch answered the failure", async () => {
	calls.move.mockRejectedValueOnce(new Error("the new account's folder is locked"));
	anotherAccount();
	failed("usage_limit", {}, agent, true, 11_009);
	await screen.findByRole("button", { name: toSpare });
	await press(toSpare);
	expect(screen.getByText("the new account's folder is locked")).toBeTruthy();
	const about = renderHook(() => useWorkAccountSwitch(agent));
	calls.move.mockRejectedValueOnce(new Error("the server is away"));
	await act(async () => about.result.current.switcher?.onSwitch("acc-spare"));
	expect(screen.getByText("the server is away")).toBeTruthy();
	expect(screen.queryByText("the new account's folder is locked")).toBeNull();
	calls.move.mockResolvedValue({ kind: "completed", conversationId: "thread" });
	await act(async () => about.result.current.switcher?.onSwitch("acc-spare"));
	expect(screen.queryByText("the server is away")).toBeNull();
	expect(screen.queryByText("the new account's folder is locked")).toBeNull();
	expect(screen.getByRole("button", { name: t("agents.chat.recovery.chooseAccount") })).toBeTruthy();
});

it.each([
	{ from: "its card", failedAtMs: 11_020 },
	{ from: "the account menu", failedAtMs: 11_021 },
])("counts a switch pressed in $from as the answer once the agent arrives, though it ended in an error", async ({ from, failedAtMs }) => {
	anotherAccount();
	calls.move.mockRejectedValue(new Error("no answer in time"));
	const view = failed("usage_limit", {}, agent, true, failedAtMs);
	await screen.findByRole("button", { name: toSpare });
	await press(toSpare);
	if (from === "the account menu") {
		const about = renderHook(() => useWorkAccountSwitch(agent));
		await act(async () => about.result.current.switcher?.onSwitch("acc-spare"));
		about.unmount();
	}
	expect(screen.getByText("no answer in time")).toBeTruthy();
	view.unmount();
	const arrived = { ...agent, credentialId: "acc-spare" };
	useStore.setState({ agents: [arrived] });
	failed("usage_limit", {}, arrived, true, failedAtMs);
	await act(async () => {});
	expect(screen.queryByText("no answer in time")).toBeNull();
	expect(usageLimitHandoffState.read("chatty", failedAtMs)?.result).toEqual({ kind: "completed", continues: false });
});

it("leaves the account to the backend while its own recovery answers the failure", async () => {
	anotherAccount();
	const fixture = chatComposerSessionFixture("claude");
	const recovery = { attemptId: "attempt-1", failureItemId: "failed-1", target: null, stopped: null, turnState: "uncertain", createdAtMs: 1 };
	const latestFailure = { itemId: "failed-1", createdAtMs: 11_010, reason: "usage_limit", userInput: "Review the login" };
	failed("usage_limit", { page: { ...fixture.page, latestFailure, recovery } as never }, agent, true, 11_010);
	await act(async () => {});
	expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual([t("agents.chat.recovery.chooseAccount")]);
});

it("says that its account is being changed instead of offering another change", () => {
	useAgentAttention.setState({ switchingAccount: { chatty: true } });
	failed("usage_limit");
	expect(screen.getByText(t("agents.row.switchingAccount"))).toBeTruthy();
	expect(screen.queryByRole("button", { name: t("agents.chat.recovery.chooseAccount") })).toBeNull();
	expect(screen.getByRole("button", { name: t("work.conversation.showWork") })).toBeTruthy();
});

it("says why a message was not sent again, and offers no second try while its composer is closed", async () => {
	resend.mockRejectedValueOnce(new Error("refused"));
	const fixture = chatComposerSessionFixture("claude");
	const actionError = "agent_conversation_store_failed";
	failed("provider_error", { ...lostConnection(fixture), actionError });
	await press(t("common.retry"));
	expect(screen.getByText(presentActionError(actionError).message)).toBeTruthy();
	cleanup();
	failed("provider_error", { ...lostConnection(fixture), phase: "connecting" });
	expect(screen.queryByRole("button", { name: t("common.retry") })).toBeNull();
});

it.each([false, true])("shows the pane's own notice, not an older failure, while a message waits for the agent to start, with the work beside: %s", (beside) => {
	const wait = { attentionId: "wait-1", kind: "resume" } as never;
	failed("usage_limit", { runtimeWait: wait }, agent, beside);
	expect(screen.queryByText(t("agents.chat.turnFailure.usageLimit"))).toBeNull();
	expect(screen.getByRole("button", { name: t("agents.chat.resumeSession") })).toBeTruthy();
});

const goOn = t("agents.chat.recovery.goOn");
const terminalAgent = { ...agent, interactionProfile: undefined, runtimeBinding: managedBindingFixture({ sessionId: "s-chatty" }) };

/** The conversation of an agent in a terminal that stands at an error, at a
 * limit that `limitResetsAtMs` ends where it is known. */
function stopped(limitResetsAtMs?: number, attentionId = "stop-1") {
	useStore.setState({
		agents: [terminalAgent],
		sessionAgentRuntimeState: {
			"s-chatty": {
				terminalEpoch: "terminal-1", revision: "1", observedThroughOutputSeq: "1", source: "provider_event",
				lifecycle: "running", activity: "waiting", attention: "error", attentionId, attentionSinceUnixMs: 5,
			},
		},
	});
	useAgentAttention.setState({ displayStates: { chatty: "error" } });
	return render(
		<WorkConversationArea rowKey="row" sideOpen>
			<WorkAgentAsks agent={terminalAgent} line={<AgentWaitBar display="error" stop={{ sinceMs: 5, limitResetsAtMs }} />} />
		</WorkConversationArea>,
	);
}

it("tells an agent in a terminal to go on, once, and says why that did not go (#4550)", async () => {
	calls.tell.mockResolvedValueOnce({ taken: false, notice: { reason: "unavailable" } });
	stopped();
	await press(goOn);
	expect(calls.tell).toHaveBeenCalledExactlyOnceWith(
		expect.anything(), { profile: "local", agentId: "chatty" }, t("agents.chat.recovery.goOnMessage"),
	);
	expect(screen.getByText(noticeText({ reason: "unavailable" }, undefined))).toBeTruthy();
	calls.tell.mockResolvedValueOnce({ taken: true });
	await press(goOn);
	expect(screen.queryByText(noticeText({ reason: "unavailable" }, undefined))).toBeNull();
	expect(screen.getByRole<HTMLButtonElement>("button", { name: goOn }).disabled).toBe(true);
	await press(goOn);
	expect(calls.tell).toHaveBeenCalledTimes(2);
});

it("asks an agent to go on once per stop, also after the person looked elsewhere (#4550)", async () => {
	calls.tell.mockResolvedValue({ taken: true });
	const enabled = () => !screen.getByRole<HTMLButtonElement>("button", { name: goOn }).disabled;
	stopped(undefined, "stop-2");
	await press(goOn);
	cleanup();
	stopped(undefined, "stop-2");
	expect(enabled()).toBe(false);
	cleanup();
	stopped(undefined, "stop-3");
	expect(enabled()).toBe(true);
});

it("tells a Chat to go on where its answer broke off, and only sends the message again where it can (#4550)", async () => {
	calls.tell.mockResolvedValue({ taken: true });
	const cut = (itemId: string, extra: Partial<AgentChatSessionView>) => {
		const session = lostConnection(chatComposerSessionFixture("claude"));
		const rows = session.page.rows.map((row) => row.item.itemId === "failed-1" ? { ...row, item: { ...row.item, itemId } } : row);
		failed("provider_error", { ...session, page: { ...session.page, latestFailure: { ...session.page.latestFailure, itemId }, rows }, ...extra });
	};
	cut("whole", {});
	expect(screen.getByRole("button", { name: t("common.retry") })).toBeTruthy();
	expect(screen.queryByRole("button", { name: goOn })).toBeNull();
	cleanup();
	cut("sent-again", { resentFailureItemId: "sent-again" });
	expect(screen.queryByRole("button", { name: goOn })).toBeNull();
	cleanup();
	const { liveText } = chatComposerSessionFixture("claude");
	cut("broken-off", { liveText: { ...liveText, read: () => [{ itemId: "half", text: "Half an ans" }] as never } });
	expect(screen.queryByRole("button", { name: t("common.retry") })).toBeNull();
	await press(goOn);
	expect(calls.tell).toHaveBeenCalledOnce();
});

it("tells no agent at its limit to go on (#4550)", () => {
	stopped(Date.now() + 3_600_000);
	expect(screen.queryByRole("button", { name: goOn })).toBeNull();
});

it("tells a Chat to go on after a fault nobody can name, not after a conversation too long for its model (#4550)", async () => {
	calls.tell.mockResolvedValue({ taken: true });
	failed("provider_error");
	await press(goOn);
	expect(calls.tell).toHaveBeenCalledOnce();
	cleanup();
	failed("context_window_exceeded");
	expect(screen.queryByRole("button", { name: goOn })).toBeNull();
});

it("keeps the line while the session holds no reason, or works again", () => {
	failed();
	expect(screen.getByText("the line")).toBeTruthy();
	cleanup();
	failed("usage_limit", { activeTurn: { turnId: "turn-2" } as never });
	expect(screen.getByText("the line")).toBeTruthy();
});

/** The week of one model full, with room left for the others. */
const modelFull = (credentialId: string, usedPercent = 100) => {
	const { usage: windows } = read(credentialId, 20);
	return {
		credentialId,
		usage: {
			...windows,
			modelWeekly: [{ model: "Opus", usedPercent, resetsAtMs: Date.now() + 3_600_000, capturedAtMs: Date.now() }],
		},
	};
};
const opusLimit = t("agents.chat.turnFailure.modelLimit", { model: "Opus" });

it.each([
	{ beside: false, failedAtMs: 12_001 },
	{ beside: true, failedAtMs: 12_002 },
])("says a limit of one model, and offers another model beside the account, with the work beside: $beside", async ({ beside, failedAtMs }) => {
	calls.launch.mockReturnValue(agentLaunchSelectionFixture({ loaded: true, model: "claude-opus-4-1" }));
	anotherAccount();
	usage = [modelFull("acc-team"), modelFull("acc-spare", 10)];
	failed("usage_limit", {}, agent, beside, failedAtMs);
	expect(await screen.findByText(opusLimit)).toBeTruthy();
	expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual([
		toSpare,
		t("agents.chat.recovery.chooseModel"),
		...(beside ? [] : [t("work.conversation.showWork")]),
	]);
	await press(t("agents.chat.recovery.chooseModel"));
	expect(useWorkSideStore.getState().byRow.get("row")).toMatchObject({ open: true, tab: "about" });
});

it("offers no account whose own limit of that model is full", async () => {
	calls.launch.mockReturnValue(agentLaunchSelectionFixture({ loaded: true, model: "claude-opus-4-1" }));
	anotherAccount();
	usage = [modelFull("acc-team"), modelFull("acc-spare")];
	failed("usage_limit", {}, agent, true, 12_003);
	expect(await screen.findByText(opusLimit)).toBeTruthy();
	expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual([
		t("agents.chat.recovery.chooseAccount"),
		t("agents.chat.recovery.chooseModel"),
	]);
});

it("keeps the account's sentence where every model is stopped", async () => {
	calls.launch.mockReturnValue(agentLaunchSelectionFixture({ loaded: true, model: "claude-opus-4-1" }));
	anotherAccount();
	failed("usage_limit", {}, agent, true, 12_004);
	await screen.findByRole("button", { name: toSpare });
	expect(screen.getByText(t("agents.chat.turnFailure.usageLimit"))).toBeTruthy();
	expect(screen.queryByRole("button", { name: t("agents.chat.recovery.chooseModel") })).toBeNull();
});

it("knows the model of an agent on the provider's default from what its session reported", async () => {
	calls.launch.mockReturnValue(agentLaunchSelectionFixture({ loaded: true, model: null }));
	anotherAccount();
	usage = [modelFull("acc-team"), modelFull("acc-spare")];
	const fixture = chatComposerSessionFixture("claude");
	const row = fixture.page?.rows[0];
	if (!fixture.page || !row) throw new Error("the fixture has a row");
	const init = { type: "provider_evidence", namespace: "provider.claude", kind: "provider_session_initialized", value: { model: "claude-opus-4-1" } };
	failed("usage_limit", {
		page: {
			...fixture.page,
			latestFailure: { itemId: "failed-1", createdAtMs: 12_005, reason: "usage_limit", userInput: "Review the login" },
			rows: [{ ...row, item: { ...row.item, itemId: "init", body: init as never } }, ...fixture.page.rows],
		},
	}, agent, true);
	expect(await screen.findByText(opusLimit)).toBeTruthy();
	expect(screen.queryByRole("button", { name: toSpare })).toBeNull();
});

it("says when the limit of the model the provider named resets, for an agent whose own isn't known", async () => {
	calls.launch.mockReturnValue(agentLaunchSelectionFixture({ loaded: true, model: null }));
	anotherAccount();
	const full = modelFull("acc-team");
	usage = [full, modelFull("acc-spare", 10)];
	const fixture = chatComposerSessionFixture("claude");
	const { page } = lostConnection(fixture);
	const [cause, last] = page.rows;
	const words = { type: "error" as const, code: "provider_assistant_error", message: "You've hit your Opus limit" };
	failed("usage_limit", {
		page: {
			...page,
			latestFailure: { itemId: "failed-1", createdAtMs: 12_006, reason: "usage_limit", userInput: "Review the login" },
			rows: [{ ...cause, item: { ...cause.item, body: words } }, last],
		},
	}, agent, true);
	const resetsAtMs = full.usage.modelWeekly[0].resetsAtMs;
	const resets = await screen.findByText(t("agents.chat.turnFailure.resets", { time: dayAndClockIn(currentLang(), resetsAtMs, Date.now()) }));
	expect(resets.getAttribute("title")).toBe(words.message);
	expect(screen.getByText(opusLimit)).toBeTruthy();
});

const terminal = managedAgentFixture({
	id: "chatty",
	provider: "claude",
	projectId: "p-api",
	sessionId: "s-chatty",
	credentialId: "acc-team",
	runtimeBinding: managedBindingFixture({ sessionId: "s-chatty" }),
});

/** One on a server without a backend: its own terminal there changes its account. */
const onItsHost: Agent = {
	...terminal,
	sessionKind: "ssh",
	runtimeBinding: {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "ssh",
		hostId: "h-1",
		sessionId: "s-chatty",
		workspaceId: "workspace-1",
		createIdempotencyKey: "create-1",
		commandBridgeNonce: "nonce-ssh",
	},
};

/** The conversation of an agent in its terminal whose Host says why its last
 * turn failed. */
function failedInTerminal(turnFailure: TerminalTurnFailure | undefined, workBeside: boolean, failedAtMs: number, shown: Agent = terminal, line = <p>the line</p>) {
	useStore.setState({
		agents: [shown],
		sessionAgentRuntimeState: {
			"s-chatty": {
				terminalEpoch: "epoch-1",
				revision: "1",
				observedThroughOutputSeq: "1",
				lifecycle: "running",
				activity: "waiting",
				attention: "error",
				attentionId: `failed-${failedAtMs}`,
				attentionSinceUnixMs: failedAtMs,
				source: "provider_event",
				...(turnFailure && { turnFailure }),
			},
		},
	});
	useAgentAttention.setState({ displayStates: { chatty: "error" } });
	return render(
		<WorkConversationArea rowKey="row" sideOpen={workBeside} openWork={workBeside ? undefined : openWork}>
			<WorkAgentAsks agent={shown} line={line} />
		</WorkConversationArea>,
	);
}

it.each([
	{ beside: false, failedAtMs: 13_001 },
	{ beside: true, failedAtMs: 13_002 },
])("switches an agent in its terminal in one press too, with the work beside: $beside", async ({ beside, failedAtMs }) => {
	calls.move.mockReturnValue(new Promise(() => {}));
	anotherAccount();
	failedInTerminal("rate_limit", beside, failedAtMs);
	expect(screen.getByRole("status").textContent).toContain(t("agents.chat.turnFailure.rateLimit"));
	await screen.findByRole("button", { name: toSpare });
	await press(toSpare);
	expect(calls.move).toHaveBeenCalledExactlyOnceWith("acc-spare");
	expect(screen.getByText(t("agents.row.switchingAccount"))).toBeTruthy();
});

it("keeps the line of an agent in its terminal whose Host gives no reason, or whose account Work can't change", () => {
	failedInTerminal(undefined, true, 13_003);
	expect(screen.getByText("the line")).toBeTruthy();
	cleanup();
	failedInTerminal("rate_limit", true, 13_004, onItsHost);
	expect(screen.getByText("the line")).toBeTruthy();
});

it("tells a terminal agent to go on after a real failure, never at a limit, whoever changes its account", () => {
	const goesOn = () => screen.queryByRole("button", { name: goOn }) !== null;
	const line = <AgentWaitBar display="error" stop={{ sinceMs: 5 }} />;
	for (const [shown, reason, offered] of [
		[terminal, "provider_error", true],
		[terminal, undefined, true],
		[terminal, "usage_limit", false],
		[terminal, "rate_limit", false],
		[onItsHost, "usage_limit", false],
		[onItsHost, "provider_error", true],
	] as const) {
		failedInTerminal(reason, false, 13_007, shown, line);
		expect(goesOn(), `${reason}`).toBe(offered);
		cleanup();
	}
});

it("says when the full account resets", async () => {
	const resetsAtMs = Date.now() + 60_000;
	anotherAccount();
	const full = read("acc-team", 100);
	usage = [{ ...full, usage: { ...full.usage, weekly: { usedPercent: 100, resetsAtMs, capturedAtMs: Date.now() } } }, read("acc-spare", 20)];
	failedInTerminal("rate_limit", true, 13_005);
	const resets = await screen.findByText(t("agents.chat.turnFailure.resets", { time: dayAndClockIn(currentLang(), resetsAtMs, Date.now()) }));
	expect(resets).toBeTruthy();
	expect(screen.getByRole("status").textContent).toContain(t("agents.chat.turnFailure.usageLimit"));
});

it("drops the reset once it has passed", async () => {
	vi.useFakeTimers({ shouldAdvanceTime: true });
	try {
		const resetsAtMs = Date.now() + 60_000;
		anotherAccount();
		const full = read("acc-team", 100);
		usage = [{ ...full, usage: { ...full.usage, weekly: { usedPercent: 100, resetsAtMs, capturedAtMs: Date.now() } } }, read("acc-spare", 20)];
		failedInTerminal("rate_limit", true, 13_006);
		const line = t("agents.chat.turnFailure.resets", { time: dayAndClockIn(currentLang(), resetsAtMs, Date.now()) });
		expect(await screen.findByText(line)).toBeTruthy();
		await act(async () => void (await vi.advanceTimersByTimeAsync(120_000)));
		expect(screen.queryByText(line)).toBeNull();
		expect(screen.getByRole("status").textContent).toContain(t("agents.chat.turnFailure.usageLimit"));
	} finally {
		vi.useRealTimers();
	}
});

it("takes the colour of what waits for the person at a limit, and red for a real failure", () => {
	const tone = () => document.querySelector("[data-tone]")?.getAttribute("data-tone");
	failed("usage_limit");
	expect(tone()).toBe("attention");
	cleanup();
	failed("provider_error");
	expect(tone()).toBe("danger");
});

/** A terminal Claude agent stopped at Claude's own limit dialog, where the
 * Host reports only `input_required` + `terminal_dialog` and the backend
 * lists the episode in `limitsReached` (#4592). */
function limitDialogInTerminal(
	workBeside: boolean,
	failedAtMs: number,
	resetsAtMs?: number,
	shown: Agent = terminal,
	line = <p>the line</p>,
) {
	const attentionId = `dialog-${failedAtMs}`;
	useStore.setState({
		agents: [shown],
		sessionAgentRuntimeState: {
			"s-chatty": {
				terminalEpoch: "epoch-1",
				revision: "1",
				observedThroughOutputSeq: "1",
				lifecycle: "running",
				activity: "waiting",
				attention: "input_required",
				attentionId,
				attentionSinceUnixMs: failedAtMs,
				inputReason: "terminal_dialog",
				source: "provider_event",
			},
		},
		sessionAgentRuntimeObservers: {
			"s-chatty": { "obs-1": "epoch-1" },
		},
	});
	useAgentAttention.setState({
		displayStates: { chatty: "input" },
		recoveryLimits:
			resetsAtMs === undefined
				? {}
				: {
						chatty: {
							agentId: "chatty",
							terminalEpoch: "epoch-1",
							attentionId,
							resetsAtMs,
						},
					},
	});
	return render(
		<WorkConversationArea rowKey="row" sideOpen={workBeside} openWork={workBeside ? undefined : openWork}>
			<WorkAgentAsks agent={shown} line={line} />
		</WorkConversationArea>,
	);
}

it.each([
	{ beside: false, failedAtMs: 14_001 },
	{ beside: true, failedAtMs: 14_002 },
])("shows the limit card and switches in one press at Claude's limit dialog, with work beside: $beside (#4592)", async ({ beside, failedAtMs }) => {
	calls.move.mockReturnValue(new Promise(() => {}));
	const resetsAtMs = Date.now() + 3_600_000;
	anotherAccount();
	usage = [read("acc-team", 30), read("acc-spare", 10)];
	limitDialogInTerminal(beside, failedAtMs, resetsAtMs);
	expect(document.querySelector("[data-tone]")?.getAttribute("data-tone")).toBe("attention");
	expect(screen.getByRole("status").textContent).toContain(t("agents.chat.turnFailure.usageLimit"));
	// Shows the backend's reset time even when the local usage snapshot lacks one.
	expect(
		screen.getByText(
			t("agents.chat.turnFailure.resets", {
				time: dayAndClockIn(currentLang(), resetsAtMs, Date.now()),
			}),
		),
	).toBeTruthy();
	// Never offers Go on, since the dialog holds the terminal's keys.
	expect(screen.queryByRole("button", { name: goOn })).toBeNull();
	await screen.findByRole("button", { name: toSpare });
	await press(toSpare);
	expect(calls.move).toHaveBeenCalledExactlyOnceWith("acc-spare");
	expect(screen.getByText(t("agents.row.switchingAccount"))).toBeTruthy();
});

it("keeps the plain waiting line for a terminal dialog not reported in limitsReached (#4592)", () => {
	limitDialogInTerminal(false, 14_003, undefined);
	expect(screen.getByText("the line")).toBeTruthy();
	expect(screen.queryByRole("status")).toBeNull();
	cleanup();
	// A stale limitsReached from an earlier dialog does not match this one.
	limitDialogInTerminal(false, 14_004, undefined);
	act(() =>
		useAgentAttention.setState({
			recoveryLimits: {
				chatty: {
					agentId: "chatty",
					terminalEpoch: "epoch-1",
					attentionId: "dialog-other",
					resetsAtMs: Date.now() + 3_600_000,
				},
			},
		}),
	);
	expect(screen.getByText("the line")).toBeTruthy();
	expect(screen.queryByRole("status")).toBeNull();
});

it("does not force-open the terminal side panel for Claude's limit dialog, but still does for other dialogs (#4592)", () => {
	const resetsAtMs = Date.now() + 3_600_000;
	limitDialogInTerminal(false, 14_005, undefined);
	cleanup();
	const { result, rerender } = renderHook(() => useWorkAttentionRouting(terminal));
	expect(result.current.dialog).toBe(JSON.stringify(["s-chatty", "epoch-1", "dialog-14005"]));
	act(() =>
		useAgentAttention.setState({
			recoveryLimits: {
				chatty: {
					agentId: "chatty",
					terminalEpoch: "epoch-1",
					attentionId: "dialog-14005",
					resetsAtMs,
				},
			},
		}),
	);
	rerender();
	expect(result.current.dialog).toBeUndefined();
});

it("does not leak a stale limitsReached reset time onto a newer typed rate_limit error (#4592)", () => {
	const staleResetAtMs = Date.now() + 3_600_000;
	anotherAccount();
	usage = [read("acc-team", 30), read("acc-spare", 10)];
	failedInTerminal("rate_limit", false, 14_006);
	act(() =>
		useAgentAttention.setState({
			recoveryLimits: {
				chatty: {
					agentId: "chatty",
					terminalEpoch: "epoch-earlier",
					attentionId: "dialog-earlier",
					resetsAtMs: staleResetAtMs,
				},
			},
		}),
	);
	expect(screen.getByRole("status").textContent).toContain(t("agents.chat.turnFailure.rateLimit"));
	expect(
		screen.queryByText(
			t("agents.chat.turnFailure.resets", {
				time: dayAndClockIn(currentLang(), staleResetAtMs, Date.now()),
			}),
		),
	).toBeNull();
});

it("keeps unchanged recoveryLimits entry references stable when another agent changes (#4592)", () => {
	const limitA = {
		agentId: "a",
		terminalEpoch: "epoch-a",
		attentionId: "dialog-a",
		resetsAtMs: 1_000,
	};
	const limitB = {
		agentId: "b",
		terminalEpoch: "epoch-b",
		attentionId: "dialog-b",
		resetsAtMs: 2_000,
	};
	useAgentAttention.getState().setRecoveryFacts({
		waits: {},
		signedOutSwitches: {},
		unknown: {},
		limitsReached: { a: { ...limitA } },
	});
	const firstA = useAgentAttention.getState().recoveryLimits.a;
	useAgentAttention.getState().setRecoveryFacts({
		waits: {},
		signedOutSwitches: {},
		unknown: {},
		limitsReached: { a: { ...limitA }, b: { ...limitB } },
	});
	expect(useAgentAttention.getState().recoveryLimits.a).toBe(firstA);
	expect(useAgentAttention.getState().recoveryLimits.b).toEqual(limitB);
});
