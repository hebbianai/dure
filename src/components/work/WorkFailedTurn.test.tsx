// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useFailureLimit } from "@/components/agents/chat/useFailureLimit";
import { HubModelOffers } from "@/components/hub/HubModelOffers";
import { AgentWaitBar } from "@/components/team/TeamAgentNow";
import { WorkAgentAsks } from "@/components/work/WorkAgentAsks";
import { useWorkAttentionRouting } from "@/components/work/useWorkSideWork";
import { useWorkAccountSwitch } from "@/components/work/useWorkAccountSwitch";
import { WorkConversation } from "@/components/work/WorkConversation";
import { WorkConversationArea } from "@/components/work/WorkConversationArea";
import { TooltipProvider } from "@/components/ui/tooltip";
import { AccountSwitchFailure, sharingNotAgreed } from "@/lib/agents/accountSwitchFailure";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { presentActionError } from "@/lib/agents/chat/actionErrorPresentation";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { chatSignInLabel } from "@/lib/agents/chat/chatSignIn";
import { presentTurnFailure, type TurnFailureReason } from "@/lib/agents/chat/turnFailureReason";
import { DELIVERY_UNCONFIRMED_WORDS } from "@/lib/agents/chat/unconfirmedDelivery";
import type { TerminalTurnFailure } from "@/lib/agents/terminalTurnFailure";
import { usageLimitHandoffState } from "@/lib/agents/usageLimitHandoffState";
import { answerHubAgentSetting } from "@/lib/hub/agentSettingBridge";
import type { HubModelOffer } from "@/lib/hub/agentSettingWire";
import { pressModelOffer, useModelOffers, useUntoldAgents } from "@/lib/hub/modelOffers";
import { currentLang, t } from "@/lib/i18n";
import { noticeText } from "@/lib/team/teamNotices";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { beginManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { dayAndClockIn } from "@/lib/ui/clockMoment";
import { clockTimeLabel } from "@/lib/ui/clockTime";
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
	movesAgent: vi.fn(async (_profileId: string, _target: string, _terminal: boolean) => true),
	tell: vi.fn<typeof import("@/lib/work/writeFirst").writeFirst>(),
	toast: vi.fn(),
	hold: vi.fn<typeof import("@/lib/ipc/dureAgentRuntimeHold").readAgentRuntimeHold>(async () => undefined),
}));
vi.mock("@/lib/ipc/dureAgentRuntimeHold", () => ({ readAgentRuntimeHold: calls.hold }));
vi.mock("@/lib/toast", async (original) => ({
	...(await original<typeof import("@/lib/toast")>()),
	showErrorToast: calls.toast,
}));
vi.mock("@/lib/agents/providerMove", async (original) => ({
	...(await original<typeof import("@/lib/agents/providerMove")>()),
	backendMovesAgent: calls.movesAgent,
}));
vi.mock("@/lib/work/writeFirst", () => ({ writeFirst: calls.tell }));
vi.mock("@/components/work/useWorkLaunchSelection", async () => {
	const { useAgentRuntimeReplacing } = await import("@/components/work/useAgentRuntimeReplacing");
	return {
		useWorkLaunchSelection: (agent: Agent) => ({ launch: calls.launch(), busy: useAgentRuntimeReplacing(agent), catalogSource: { key: "models", load: async () => ({ models }) } }),
	};
});
vi.mock("@/lib/agents/backendLoginRegistry", async (original) => ({
	...(await original<typeof import("@/lib/agents/backendLoginRegistry")>()),
	useBackendLogins: (profileId?: string) => calls.logins(profileId),
}));
vi.mock("@/lib/agents/agentCredentialPort", () => ({
	agentCredentialPort: () => ({ switch: calls.move, applyPending: vi.fn(), cancelPending: vi.fn() }),
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	usageRecent: vi.fn(async () => ({ claudeLogins: usage, antigravityLogins: usage, codexLogins: usage, codexAccounts: [], claude: {}, codex: {} })),
}));
vi.mock("@/components/agents/chat/useAgentChatSession", () => ({ useAgentChatSession: () => calls.session() }));
vi.mock("@/components/work/useWorkSignInBesideSide", () => ({ useWorkSignInBesideSide: () => ({ open: calls.place }) }));
vi.mock("@/components/work/WorkSignInPanel", () => ({ WorkSignInPanel: () => null }));

type AccountMove = ReturnType<typeof import("@/lib/agents/agentCredentialPort").agentCredentialPort>["switch"];

const unread = { registry: undefined, loading: false, failed: false, observing: false, retry: () => {} };

/** The models the login reports, in the provider's order. */
const models = [
	{ value: "claude-opus-5.5", displayName: "Claude Opus 5.5", supportsEffort: true, supportedEffortLevels: ["high"] },
	{ value: "gemini-4-neon", displayName: "Gemini 4 Neon", supportsEffort: true, supportedEffortLevels: ["high"] },
];

/** What this computer read of its accounts. */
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
function failed(reason?: TurnFailureReason, session: Partial<AgentChatSessionView> = {}, shown: Agent = agent, workBeside = false, createdAtMs = 5) {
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

it("says why the turn can't be tried again once the message it held was deleted, as the pane does (#5119)", () => {
	const { page } = lostConnection(chatComposerSessionFixture("claude"));
	const [cause, ended] = page.rows;
	// The backend gives the message's own row as the fact, and keeps no
	// message of the turn to send again.
	const body = { type: "provider_evidence" as const, namespace: "dure.delivery", kind: "deleted", value: { clientMessageId: "message-1", message: true } };
	const gone = { ...cause!, item: { ...cause!.item, itemId: "gone", body } };
	failed("provider_error", {
		page: { ...page, latestFailure: { ...page.latestFailure, userInput: null }, rows: [gone, cause!, ended!] },
	});
	expect(screen.getByText(t("agents.chat.turnFailure.heldDeleted"))).toBeTruthy();
	expect(screen.queryByRole("button", { name: t("common.retry") })).toBeNull();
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
	expect(screen.queryByRole("button", { name: t("agents.chat.recovery.chooseAccount") })).toBeNull();
	expect(useWorkSideStore.getState().byRow.get("row")).toBeUndefined();
	// The pane answers the same failure no second time.
	expect(usageLimitHandoffState.read("chatty", failedAtMs)?.result.kind).toBe("pending");
	await act(async () => finish({ kind: "completed", conversationId: "thread", runtime: { continuesTurnStoppedBy: "usage_limit" } } as never));
	expect(usageLimitHandoffState.read("chatty", failedAtMs)?.result).toEqual({ kind: "completed", continues: true });
});

it("offers choosing any other account beside the recommended switch before any retry failure (#5178)", async () => {
	anotherAccount();
	failed("usage_limit", {}, agent, true, 1_010);
	await screen.findByRole("button", { name: toSpare });
	expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual([
		toSpare,
		t("agents.chat.recovery.chooseAccount"),
	]);
	await press(t("agents.chat.recovery.chooseAccount"));
	expect(calls.move).not.toHaveBeenCalled();
	expect(useWorkSideStore.getState().byRow.get("row")).toMatchObject({ open: true, tab: "about" });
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
		t("agents.chat.recovery.chooseAccount"),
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

const toCodex = t("agents.chat.recovery.goOnWith", { provider: "Codex" });

/** Every Claude account at its limit, and a Codex account with room. */
function codexHasRoom() {
	useStore.setState({
		accounts: [
			{ id: "acc-team", provider: "claude", name: "Team", dir: "/accounts/claude-team" },
			{ id: "acc-codex", provider: "codex", name: "Codex work", dir: "/accounts/codex-work" },
		],
	});
	usage = [read("acc-team", 100), read("acc-codex", 10)];
	calls.launch.mockReturnValue(agentLaunchSelectionFixture({ loaded: true, permissionMode: "auto_edit" }));
}

it("goes on with Codex in one press where no Claude account has room, and says that it moves (#2857)", async () => {
	calls.move.mockReturnValue(new Promise(() => {}));
	codexHasRoom();
	failedInTerminal("usage_limit", true, 13_101);
	await screen.findByRole("button", { name: toCodex });
	await press(toCodex);
	expect(calls.move).toHaveBeenCalledExactlyOnceWith("acc-codex", { targetProviderId: "codex" });
	expect(screen.getByRole("button", { name: t("agents.chat.recovery.goOnWithMoving", { provider: "Codex" }) })).toBeTruthy();
	expect(screen.queryByText(t("agents.row.switchingAccount"))).toBeNull();
});

it("offers Codex too while the agent waits for the reset, and keeps its line without one (#2857)", async () => {
	const waits = (failedAtMs: number) => {
		const shown = failedInTerminal(undefined, true, failedAtMs);
		act(() => useAgentAttention.setState({ displayStates: { chatty: "waiting" }, recoveryWaits: { chatty: resetsAtMs }, waitedLimits: { chatty: { agentId: "chatty", terminalEpoch: "epoch-1", attentionId: `failed-${failedAtMs}`, resetsAtMs } } }));
		return shown;
	};
	codexHasRoom();
	const card = waits(13_105);
	await screen.findByRole("button", { name: toCodex });
	expect(screen.getByText(t("agents.chat.recovery.continuesAt", { time: clockTimeLabel(resetsAtMs, currentLang()) }), { exact: false })).toBeTruthy();
	card.unmount();
	usage = [read("acc-team", 100), read("acc-codex", 100)];
	waits(13_106);
	await act(async () => {});
	await act(async () => {});
	expect(screen.getByText("the line")).toBeTruthy();
});

it("says that Codex takes over once the unsent text is gone, in place of the button (#2857)", async () => {
	const waits = t("agents.chat.recovery.goOnWithAfterInput", { provider: "Codex" });
	codexHasRoom();
	failedInTerminal("usage_limit", true, 13_107);
	await screen.findByRole("button", { name: toCodex });
	act(() => useAgentAttention.setState({ movesHeldForText: { chatty: true } }));
	expect(screen.getByText(waits)).toBeTruthy();
	expect(screen.queryByRole("button", { name: toCodex })).toBeNull();
	act(() => useAgentAttention.setState({ movesHeldForText: {} }));
	expect(screen.queryByText(waits)).toBeNull();
});

it("says what keeps the agent on Claude, once, and offers the press again (#2857)", async () => {
	const refusal = new DureBackendRequestError("agent_runtime_source_busy", "busy", { kind: "operation", disposition: "retry_same" });
	calls.move.mockRejectedValue(new AccountSwitchFailure("account_move_unsent_text", "Unsent text.", refusal));
	codexHasRoom();
	failedInTerminal("usage_limit", true, 13_102);
	await screen.findByRole("button", { name: toCodex });
	await press(toCodex);
	expect(await screen.findAllByText(/Unsent text\./)).toHaveLength(1);
	expect(screen.getByRole("button", { name: toCodex })).toBeTruthy();
});

it("names the next login once the first one's folder is taken, also after a switch that only asked (#2857)", async () => {
	const spare = t("agents.chat.recovery.goOnWithAccount", { provider: "Codex", account: "Codex spare" });
	calls.move
		.mockRejectedValueOnce(new AccountSwitchFailure("account_switch_folder_in_use", "Codex work's folder is taken."))
		.mockRejectedValueOnce(sharingNotAgreed());
	codexHasRoom();
	useStore.setState({
		accounts: [
			...useStore.getState().accounts,
			{ id: "acc-codex-spare", provider: "codex", name: "Codex spare", dir: "/accounts/codex-spare" },
			{ id: "acc-spare", provider: "claude", name: "Spare", dir: "/accounts/claude-spare" },
		],
	});
	usage = [...usage, read("acc-codex-spare", 50), read("acc-spare", 100)];
	failedInTerminal("usage_limit", true, 13_110);
	await screen.findByRole("button", { name: toCodex });
	await press(toCodex);
	await screen.findByRole("button", { name: spare });
	const { result } = renderHook(() => useWorkAccountSwitch(terminal));
	await act(async () => result.current.switcher?.onSwitch("acc-spare"));
	expect(calls.move).toHaveBeenCalledTimes(2);
	expect(screen.getByRole("button", { name: spare })).toBeTruthy();
	expect(screen.queryByRole("button", { name: toCodex })).toBeNull();
});

it.each([
	{ why: "an older backend", failedAtMs: 13_103, moves: false, mode: "auto_edit" as const },
	{ why: "an agent in Plan", failedAtMs: 13_104, moves: true, mode: "plan" as const },
])("offers no other provider for $why (#2857)", async ({ failedAtMs, moves, mode }) => {
	calls.movesAgent.mockResolvedValueOnce(moves);
	codexHasRoom();
	calls.launch.mockReturnValue(agentLaunchSelectionFixture({ loaded: true, permissionMode: mode }));
	failedInTerminal("usage_limit", true, failedAtMs);
	await act(async () => {});
	await act(async () => {});
	expect(screen.queryByRole("button", { name: toCodex })).toBeNull();
	expect(screen.getByRole("button", { name: t("agents.chat.recovery.chooseAccount") })).toBeTruthy();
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

/** An agent on a login with limits per group of models, in its terminal and
 * as a Chat. */
const grouped = { ...terminal, provider: "antigravity" as const };
const groupedChat = { ...agent, provider: "antigravity" as const };
const claudeGroup = "Claude and GPT models";
const withNeon = t("agents.chat.recovery.goOnWithModel", { model: "Gemini 4 Neon" });
const resetsAtMs = Date.now() + 3_600_000;

/** `grouped`'s login: its Claude group full, the Gemini one at `gemini`. */
function groupLimit(gemini: number, launch: Partial<ReturnType<typeof agentLaunchSelectionFixture>> = {}) {
	const switchSelection = vi.fn(async (update: (source: unknown) => unknown) => {
		update({ model: "claude-opus-5.5", effort: "high", permissionMode: "default" });
		return { outcome: "applied" as const };
	});
	calls.launch.mockReturnValue(agentLaunchSelectionFixture({ loaded: true, model: "claude-opus-5.5", effort: "high", switchSelection: switchSelection as never, ...launch }));
	useStore.setState({ accounts: [{ id: "acc-team", provider: "antigravity", name: "Team", dir: "/accounts/antigravity-team" }] });
	const window = (group: string, usedPercent: number) => ({ group, window: "5h", usedPercent, resetsAtMs, capturedAtMs: Date.now() });
	usage = [{
		credentialId: "acc-team",
		usage: { ...read("acc-team", 0).usage, fiveHour: null, weekly: null, modelWeekly: [], quotaGroups: [], groupWindows: [window(claudeGroup, 100), window("Gemini Models", gemini)] },
	}];
	return switchSelection;
}
/** The backend read the limit; the Host gave no reason. */
const stoppedAtGroup = (failedAtMs: number, over: { attentionId?: string } = {}) => {
	const shown = failedInTerminal(undefined, true, failedAtMs, grouped);
	const stop = Object.values(useStore.getState().sessionAgentRuntimeState)[0];
	if (!stop?.attentionId) throw new Error("the Host reports the stop");
	const { terminalEpoch, attentionId } = stop;
	act(() => useAgentAttention.setState({ recoveryLimits: { chatty: { agentId: "chatty", terminalEpoch, attentionId, resetsAtMs, ...over } } }));
	return shown;
};
const choices = () => screen.getAllByRole("button").map((button) => button.textContent);

it.each(["terminal", "chat"])("names the group a %s agent's login used up, and goes on with a model that has room in one press (#4621)", async (kind) => {
	calls.tell.mockResolvedValue({ taken: true });
	const switched = groupLimit(2);
	if (kind === "terminal") stoppedAtGroup(14_001);
	else failed("usage_limit", {}, groupedChat, true, 14_002);
	await screen.findByRole("button", { name: withNeon });
	expect(screen.getByRole("status").textContent).toContain(t("agents.chat.turnFailure.groupLimit", { model: claudeGroup }));
	expect(screen.getByText(t("agents.chat.turnFailure.resets", { time: dayAndClockIn(currentLang(), resetsAtMs, Date.now()) }))).toBeTruthy();
	expect(choices()).toEqual([withNeon, t("agents.chat.recovery.chooseAccount")]);
	await press(withNeon);
	expect(switched).toHaveBeenCalledOnce();
	expect(switched.mock.calls[0]?.[0]({ model: "claude-opus-5.5", effort: "high", permissionMode: "default" })).toEqual({ model: "gemini-4-neon", effort: "high", permissionMode: "default" });
	expect(calls.tell).toHaveBeenCalledOnce();
	// It was told: a second press would tell it twice.
	expect(screen.queryByRole("button", { name: withNeon })).toBeNull();
});

it("offers the model to a terminal agent that goes on by itself after the reset, and its line without one (#4621)", async () => {
	calls.tell.mockResolvedValue({ taken: true });
	const continuesAtMs = resetsAtMs + 60_000;
	const waiting = (failedAtMs: number, waitsAt = `failed-${failedAtMs}`) => {
		const shown = failedInTerminal(undefined, true, failedAtMs, grouped);
		act(() => useAgentAttention.setState({ displayStates: { chatty: "waiting" }, recoveryWaits: { chatty: continuesAtMs }, recoveryLimits: {}, waitedLimits: { chatty: { agentId: "chatty", terminalEpoch: "epoch-1", attentionId: waitsAt, resetsAtMs } } }));
		return shown;
	};
	const switched = groupLimit(2);
	const card = waiting(14_050);
	await screen.findByRole("button", { name: withNeon });
	expect(screen.queryByText("the line")).toBeNull();
	expect(screen.getByRole("status").textContent).toContain(t("agents.chat.turnFailure.groupLimit", { model: claudeGroup }));
	// It still says that it goes on by itself, and no other time.
	expect(screen.queryByText(t("agents.chat.turnFailure.resets", { time: dayAndClockIn(currentLang(), resetsAtMs, Date.now()) }))).toBeNull();
	expect(screen.getByText(t("agents.chat.recovery.continuesAt", { time: clockTimeLabel(continuesAtMs, currentLang()) }), { exact: false })).toBeTruthy();
	// The phone is offered the same.
	const phone = render(<HubModelOffers />);
	await waitFor(() => expect(useModelOffers.getState().chatty?.offer).toMatchObject({ group: claudeGroup, model: "gemini-4-neon" }));
	phone.unmount();
	await press(withNeon);
	expect(switched).toHaveBeenCalledOnce();
	expect(calls.tell).toHaveBeenCalledOnce();
	card.unmount();

	// No group has room.
	groupLimit(100);
	const full = waiting(14_051);
	await act(async () => {});
	expect(screen.getByText("the line")).toBeTruthy();
	expect(screen.queryByRole("button")).toBeNull();
	full.unmount();

	// The wait was for an earlier stop: this error is another one.
	groupLimit(2);
	waiting(14_052, "failed-earlier");
	render(<HubModelOffers />);
	await act(async () => {});
	expect(useModelOffers.getState().chatty).toBeUndefined();
	expect(screen.getByText("the line")).toBeTruthy();
	expect(screen.queryByRole("button")).toBeNull();
	act(() => useAgentAttention.setState({ recoveryWaits: {}, waitedLimits: {} }));
});

it("offers the model to a Chat that goes on by itself after the reset too (#4621)", async () => {
	calls.tell.mockResolvedValue({ taken: true });
	const waiting = (failedAtMs: number, faults = {}) => {
		const shown = failed("usage_limit", {}, groupedChat, true, failedAtMs);
		act(() => useAgentAttention.setState({ displayStates: { chatty: "waiting" }, recoveryWaits: { chatty: resetsAtMs + 60_000 }, recoveryFaults: faults }));
		return shown;
	};
	const switched = groupLimit(2);
	const card = waiting(14_053);
	await press(await screen.findByRole("button", { name: withNeon }).then(() => withNeon));
	expect(switched).toHaveBeenCalledOnce();
	expect(calls.tell).toHaveBeenCalledOnce();
	card.unmount();

	groupLimit(100);
	const full = waiting(14_054);
	await act(async () => {});
	expect(screen.getByText("the line")).toBeTruthy();
	full.unmount();

	// It waits after a passing fault, not for a reset.
	groupLimit(2);
	waiting(14_055, { chatty: { cause: "overloaded" } });
	await act(async () => {});
	expect(screen.getByText("the line")).toBeTruthy();
	act(() => useAgentAttention.setState({ recoveryWaits: {}, recoveryFaults: {} }));
});

it.each(["refused", "failed", "pending"] as const)("tells the agent nothing while its model hasn't changed: %s (#4621)", async (outcome) => {
	groupLimit(2, {
		switchSelection: (async () => ({ outcome, error: { code: "x", message: "x", retryable: false } })) as never,
	});
	stoppedAtGroup({ refused: 14_003, failed: 14_004, pending: 14_011 }[outcome]);
	await screen.findByRole("button", { name: withNeon });
	await press(withNeon);
	expect(calls.tell).not.toHaveBeenCalled();
	expect(screen.queryByText(t("agents.chat.recovery.goOnWithModelFailed")) !== null).toBe(outcome === "refused");
	// A lost answer doesn't say that the model stayed.
	expect(screen.queryByText(t("agents.chat.recovery.goOnWithModelUnconfirmed")) !== null).toBe(outcome === "failed");
	expect(screen.getByRole("button", { name: withNeon })).toBeTruthy();
});

it.each([
	["agent_background_work", "this stop"],
	["agent_input_pending", "this stop"],
	// The agent worked since and stopped again: its backend tells it nothing.
	["agent_background_work", "an earlier stop"],
	["agent_input_pending", undefined],
	[undefined, "this stop"],
] as const)("says what holds the change of model, %s, and who tells the agent then, going on from %s (#4621)", async (reason, from) => {
	const at = 14_030;
	const model = "Gemini 4 Neon";
	calls.hold.mockResolvedValue(reason);
	groupLimit(2, {
		pending: {
			requestId: "change-1",
			selection: { model: "gemini-4-neon", effort: "high", permissionMode: "default" },
			...(from && { goesOnFrom: `epoch-1:${from === "this stop" ? `failed-${at}` : "failed-1"}` }),
		},
	});
	stoppedAtGroup(at);
	const until = t(
		reason === undefined
			? "agents.chat.recovery.goOnWithModelAfterRest"
			: reason === "agent_input_pending"
				? "agents.chat.recovery.goOnWithModelAfterInput"
				: "agents.chat.recovery.goOnWithModelAfterWork",
		{ model },
	);
	const then = t(
		from !== "this stop"
			? "agents.chat.recovery.goOnWithModelThenTell"
			: reason === "agent_input_pending"
				? "agents.chat.recovery.goOnWithModelThenToldIfCleared"
				: "agents.chat.recovery.goOnWithModelThenTold",
	);
	expect(await screen.findByText(`${until} ${then}`)).toBeTruthy();
	expect(calls.hold).toHaveBeenCalledWith("local", "chatty");
	expect(screen.queryByRole("button", { name: withNeon })).toBeNull();
	expect(calls.tell).not.toHaveBeenCalled();
	// The phone's row says the same, also while this window is hidden.
	cleanup();
	calls.hold.mockClear();
	const hidden = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
	render(<HubModelOffers />);
	await waitFor(() => expect(useModelOffers.getState().chatty?.waits).toEqual({
		group: claudeGroup,
		name: model,
		after: reason === undefined ? "rest" : reason === "agent_input_pending" ? "input" : "work",
		...(from === "this stop" && { told: true }),
	}));
	expect(calls.hold).toHaveBeenCalledWith("local", "chatty");
	expect(() => pressModelOffer("chatty", { stop: `epoch-1:failed-${at}`, model: "gemini-4-neon" })).toThrow();
	hidden.mockRestore();
});

it("still says a change of model waits once another agent used up the group it moves to (#4621)", async () => {
	const at = 14_037;
	calls.hold.mockResolvedValue("agent_background_work");
	groupLimit(100, {
		pending: {
			requestId: "change-full",
			selection: { model: "gemini-4-neon", effort: "high", permissionMode: "default" },
			goesOnFrom: `epoch-1:failed-${at}`,
		},
	});
	stoppedAtGroup(at);
	expect(await screen.findByText(t("agents.chat.recovery.goOnWithModelAfterWork", { model: "Gemini 4 Neon" }), { exact: false })).toBeTruthy();
	expect(screen.queryByRole("button", { name: withNeon })).toBeNull();
	render(<HubModelOffers />);
	await waitFor(() => expect(useModelOffers.getState().chatty?.waits).toMatchObject({ after: "work", told: true }));
});

it("knows a Chat's stop in the wish its backend keeps (#4621)", async () => {
	groupLimit(2, {
		pending: {
			requestId: "change-chat",
			selection: { model: "gemini-4-neon", effort: "high", permissionMode: "default" },
			goesOnFrom: "failed-kept",
		},
	});
	const { page } = chatComposerSessionFixture("claude");
	const latestFailure = { itemId: "failed-kept", createdAtMs: 14_034, reason: "usage_limit" as const, userInput: "Review the login" };
	failed("usage_limit", { page: page && { ...page, latestFailure } }, groupedChat, true);
	expect(await screen.findByText(t("agents.chat.recovery.goOnWithModelThenTold"), { exact: false })).toBeTruthy();
});

it("asks for the wish with its press, and leaves the telling to the backend that keeps the change (#4621)", async () => {
	const switchSelection = vi.fn(async (..._asked: unknown[]) => ({ outcome: "pending" as const }));
	groupLimit(2, { switchSelection: switchSelection as never });
	stoppedAtGroup(14_032);
	await screen.findByRole("button", { name: withNeon });
	await press(withNeon);
	expect(switchSelection.mock.calls[0]?.[2]).toMatchObject({ goesOn: true });
	expect(calls.tell).not.toHaveBeenCalled();
});

it("offers the press again once the change of model ended without applying (#4621)", async () => {
	groupLimit(2, {
		pending: {
			requestId: "change-ended",
			selection: { model: "gemini-4-neon", effort: "high", permissionMode: "default" },
			goesOnFrom: "epoch-1:failed-14033",
			error: "deadline_passed",
		},
	});
	stoppedAtGroup(14_033);
	expect(await screen.findByRole("button", { name: withNeon })).toBeTruthy();
});

it("offers the same in the Chat beside the card, and a press in either answers both (#4621)", async () => {
	const height = vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(600);
	calls.tell.mockResolvedValue({ taken: true });
	const switched = groupLimit(2);
	const fixture = chatComposerSessionFixture("claude");
	const row = fixture.page?.rows[0];
	if (!fixture.page || !row) throw new Error("the fixture has a row");
	const latestFailure = { itemId: "failed-beside", createdAtMs: 14_010, reason: "usage_limit" as const, userInput: "Review the login" };
	const item = { ...row.item, turnId: "turn-beside", createdAtMs: 14_010 };
	const asked = { ...row, item: { ...item, itemId: "asked-beside", body: { type: "message" as const, role: "user" as const, markdown: "Review the login" } } };
	const stopped = {
		cursor: { ...row.cursor, sequence: 2 },
		item: { ...item, itemId: "failed-beside", body: { type: "lifecycle" as const, state: "turn_failed" as const, detail: "usage_limit" } },
	};
	failed("usage_limit", { page: { ...fixture.page, rows: [asked, stopped], latestFailure } as never }, groupedChat, true);
	render(<TooltipProvider><WorkConversation agent={groupedChat} /></TooltipProvider>);
	await waitFor(() => expect(screen.getAllByRole("button", { name: withNeon })).toHaveLength(2));
	expect(screen.queryByRole("button", { name: t("agents.chat.recovery.chooseModel") })).toBeNull();
	const [, inChat] = screen.getAllByRole("button", { name: withNeon });
	await act(async () => void fireEvent.click(inChat as HTMLElement));
	expect(switched).toHaveBeenCalledOnce();
	expect(calls.tell).toHaveBeenCalledOnce();
	expect(screen.queryByRole("button", { name: withNeon })).toBeNull();
	height.mockRestore();
});

it.each(["terminal", "chat"])("offers a phone the same press for a %s agent, and says on its row what came of it (#4621)", async (kind) => {
	const switched = groupLimit(2);
	const itemId = "failed-phone";
	if (kind === "terminal") stoppedAtGroup(14_020);
	else {
		const { page } = chatComposerSessionFixture("claude");
		failed("usage_limit", { page: page && { ...page, latestFailure: { itemId, createdAtMs: 14_021, reason: "usage_limit", userInput: "Review the login" } } }, groupedChat);
		useAgentAttention.setState({ chatLimits: { chatty: { agentId: "chatty", terminalEpoch: "interaction-chatty:timeline-1", attentionId: itemId, resetsAtMs } } });
	}
	cleanup();
	useStore.setState({ agents: [kind === "terminal" ? grouped : groupedChat] });
	render(<HubModelOffers />);
	const offered = () => useModelOffers.getState().chatty?.offer;
	await waitFor(() => expect(offered()).toMatchObject({ group: claudeGroup, model: "gemini-4-neon", name: "Gemini 4 Neon" }));
	expect(offered()).not.toHaveProperty("moving");
	const { stop = "", model = "" } = offered() ?? {};
	if (kind === "chat") expect(stop).toBe(itemId);
	const answers: unknown[] = [];
	const fromPhone = (setting: { stop: string; model: string }) =>
		act(() => answerHubAgentSetting(
			{ request_id: "r", agent_id: "chatty", setting: { kind: "go_on_with_model", ...setting } },
			async (_, reply) => void answers.push(reply.applied || reply.code),
		));

	// A stop or a model the row no longer shows changes nothing.
	await fromPhone({ stop: "an-earlier-stop", model });
	await fromPhone({ stop, model: "claude-opus-5.5" });
	expect(answers).toEqual(["apply_failed", "apply_failed"]);
	expect(switched).not.toHaveBeenCalled();

	calls.tell.mockResolvedValue({ taken: false, notice: { reason: "unavailable" } });
	await fromPhone({ stop, model });
	await waitFor(() => expect(offered()?.failed).toBe("untold"));
	calls.tell.mockResolvedValue({ taken: true });
	await fromPhone({ stop, model });
	expect(answers.slice(2)).toEqual([true, true]);
	expect(calls.tell).toHaveBeenCalledTimes(2);
	// It was told: nothing is offered, and a late second press tells it nothing.
	await waitFor(() => expect(offered()).toBeUndefined());
	await fromPhone({ stop, model });
	expect(answers.slice(4)).toEqual(["apply_failed"]);
	expect(calls.tell).toHaveBeenCalledTimes(2);
});

it("says on the desktop and on the phone's row that a restarted terminal agent wasn't told (#4621)", async () => {
	let answer = (_: Awaited<ReturnType<typeof import("@/lib/work/writeFirst").writeFirst>>) => {};
	calls.tell.mockReturnValue(new Promise((resolve) => { answer = resolve; }));
	groupLimit(2);
	stoppedAtGroup(14_023);
	cleanup();
	useStore.setState({ agents: [grouped] });
	render(<HubModelOffers />);
	await waitFor(() => expect(useModelOffers.getState().chatty).toBeDefined());
	await act(async () => pressModelOffer("chatty", useModelOffers.getState().chatty?.offer as HubModelOffer));
	expect(calls.tell).toHaveBeenCalledOnce();
	// The model's own runtime took over. The backend still lists the old stop.
	act(() => useStore.setState({ sessionAgentRuntimeState: {} }));
	await act(async () => answer({ taken: false, notice: { reason: "unavailable" } }));
	expect(calls.toast).toHaveBeenCalledWith(expect.stringContaining(t("agents.chat.recovery.goOnWithModelUntold", { model: "Gemini 4 Neon" })));
	// The phone's row says it too, until the agent works again.
	const untold = () => useUntoldAgents.getState().chatty;
	expect(untold()).toBe(true);
	act(() => useAgentAttention.setState({ displayStates: { chatty: "waiting" } }));
	expect(untold()).toBeDefined();
	act(() => useAgentAttention.setState({ displayStates: { chatty: "working" } }));
	expect(untold()).toBeUndefined();
});

it.each([
	["works", ["working"], 14_038],
	["worked and rests again", ["working", "waiting"], 14_039],
] as const)("keeps nothing for the phone where the agent %s by the time its message is refused (#4621)", async (_, states, at) => {
	let answer = (_: Awaited<ReturnType<typeof import("@/lib/work/writeFirst").writeFirst>>) => {};
	calls.tell.mockReturnValue(new Promise((resolve) => { answer = resolve; }));
	groupLimit(2);
	const card = stoppedAtGroup(at);
	await screen.findByRole("button", { name: withNeon });
	await press(withNeon);
	expect(calls.tell).toHaveBeenCalledOnce();
	card.unmount();
	// Someone told it in its terminal meanwhile.
	for (const state of states) act(() => useAgentAttention.setState({ displayStates: { chatty: state } }));
	await act(async () => answer({ taken: false, notice: { reason: "unavailable" } }));
	expect(calls.toast).toHaveBeenCalled();
	expect(useUntoldAgents.getState().chatty).toBeUndefined();
});

it("offers a phone no model, and a desktop no press, while the agent's account changes (#4621)", async () => {
	groupLimit(2);
	stoppedAtGroup(14_024);
	render(<HubModelOffers />);
	await waitFor(() => expect(useModelOffers.getState().chatty).toBeDefined());
	let ended = () => {};
	act(() => { ended = beginManagedCredentialSwitchTransition("chatty"); });
	expect(useModelOffers.getState().chatty).toBeUndefined();
	// Its model stays, so the button doesn't say that it changes.
	expect((screen.getByRole("button", { name: withNeon }) as HTMLButtonElement).disabled).toBe(true);
	act(() => ended());
	await waitFor(() => expect(useModelOffers.getState().chatty?.offer?.moving).toBeUndefined());
	expect(useModelOffers.getState().chatty).toBeDefined();
});

it("offers a phone no model once the agent stands on its limit no more (#4621)", async () => {
	groupLimit(2);
	stoppedAtGroup(14_022);
	render(<HubModelOffers />);
	await waitFor(() => expect(useModelOffers.getState().chatty).toBeDefined());
	act(() => useAgentAttention.setState({ recoveryLimits: {} }));
	expect(useModelOffers.getState().chatty).toBeUndefined();
});

it("offers no model where the login's other group is used up too (#4621)", async () => {
	groupLimit(100);
	stoppedAtGroup(14_005);
	expect(await screen.findByText(t("agents.chat.turnFailure.groupLimit", { model: claudeGroup }))).toBeTruthy();
	expect(choices()).toEqual([t("agents.chat.recovery.chooseAccount")]);
});

it("says so where the model changed and the agent wasn't told, on the card or once it is gone (#4621)", async () => {
	const notice = { reason: "unavailable" as const };
	const untold = t("agents.chat.recovery.goOnWithModelUntold", { model: "Gemini 4 Neon" });
	const reason = noticeText(notice, undefined);
	calls.tell.mockResolvedValue({ taken: false, notice });
	groupLimit(2);
	// A stop of its own: the fixture's was already told to go on.
	const { page } = chatComposerSessionFixture("claude");
	const latestFailure = { itemId: "failed-untold", createdAtMs: 14_006, reason: "usage_limit" as const, userInput: "Review the login" };
	failed("usage_limit", { page: page && { ...page, latestFailure } }, groupedChat, true);
	await screen.findByRole("button", { name: withNeon });
	await press(withNeon);
	expect(await screen.findByText(`${untold} ${t("agents.chat.recovery.goOnAgain")} ${reason}`)).toBeTruthy();
	expect(screen.getByRole("button", { name: withNeon })).toBeTruthy();
	// A reason that only says it didn't go through adds nothing.
	calls.tell.mockResolvedValue({ taken: false, notice: { reason: "something_new" } });
	await press(withNeon);
	expect(await screen.findByText(`${untold} ${t("agents.chat.recovery.goOnAgain")}`)).toBeTruthy();
	cleanup();

	let answer = (_: Awaited<ReturnType<typeof import("@/lib/work/writeFirst").writeFirst>>) => {};
	calls.tell.mockReturnValue(new Promise((resolve) => { answer = resolve; }));
	const card = stoppedAtGroup(14_007);
	await screen.findByRole("button", { name: withNeon });
	await press(withNeon);
	card.unmount();
	await act(async () => answer({ taken: false, notice }));
	// No button is left to press.
	expect(calls.toast).toHaveBeenCalledWith(`${untold} ${reason}`);
});

it("keeps the group that stopped the turn, and reads which others have room while the card stands (#4621)", async () => {
	groupLimit(100);
	const failure = { itemId: "failed-room", createdAtMs: 14_009, reason: "usage_limit" as const };
	const account = (reading?: unknown) => ({ id: "acc-team", name: "Team", dir: "/accounts/antigravity-team", reading }) as never;
	const { result, rerender } = renderHook(
		({ pool, model }: { pool: never[]; model: string }) =>
			useFailureLimit({ agentId: "chatty", provider: "antigravity", currentCredentialId: "acc-team", model, pool, failure }),
		{ initialProps: { pool: [account()], model: "claude-opus-5.5" } },
	);
	await waitFor(() => expect(result.current).toMatchObject({ model: claudeGroup, groups: { withRoom: [] }, resetsAtMs }));
	groupLimit(0);
	rerender({ pool: [account({ signedIn: true, usage: null })], model: "gemini-4-neon" });
	await waitFor(() => expect(result.current).toMatchObject({ model: claudeGroup, groups: { withRoom: ["Gemini Models"] }, resetsAtMs }));
	// Nothing is read of the login any more: the group stays, its room doesn't.
	usage = [];
	rerender({ pool: [account({ signedIn: true, usage: null })], model: "gemini-4-neon" });
	await waitFor(() => expect(result.current).toMatchObject({ model: claudeGroup, groups: { withRoom: [] }, resetsAtMs }));
});

it("offers no room of the login that stopped once the agent runs on another (#4621)", async () => {
	groupLimit(2);
	const failure = {
		itemId: "failed-moved", createdAtMs: 14_012, reason: "usage_limit" as const,
		login: { provider: "antigravity" as const, credentialId: "acc-team" },
	};
	const pool = [{ id: "acc-team", name: "Team", dir: "/accounts/antigravity-team" }] as never[];
	const { result, rerender } = renderHook(
		({ on }: { on: string }) =>
			useFailureLimit({ agentId: "chatty", provider: "antigravity", currentCredentialId: on, model: "claude-opus-5.5", pool, failure }),
		{ initialProps: { on: "acc-team" } },
	);
	await waitFor(() => expect(result.current).toMatchObject({ model: claudeGroup, groups: { withRoom: ["Gemini Models"] } }));
	rerender({ on: "acc-spare" });
	expect(result.current).toMatchObject({ model: claudeGroup, groups: { withRoom: [] } });
	expect(result.current?.resetsAtMs).toBeUndefined();
});

it("doesn't call another failure of the terminal agent a limit (#4621)", () => {
	groupLimit(2);
	stoppedAtGroup(14_008, { attentionId: "an-earlier-stop" });
	expect(screen.getByText("the line")).toBeTruthy();
	expect(screen.queryByText(t("agents.chat.turnFailure.groupLimit", { model: claudeGroup }))).toBeNull();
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

const HOUR_MS = 3_600_000;
const resetsText = (atMs: number) => t("agents.chat.turnFailure.resets", { time: dayAndClockIn(currentLang(), atMs, Date.now()) });
/** Any line that says when a limit resets, whatever its time. */
const saysReset = () => screen.queryByText((text) => text.includes(t("agents.chat.turnFailure.resets", { time: "" }).trim())) !== null;
const noFacts = { waits: {}, signedOutSwitches: {}, unknown: {} };
/** The backend lists the Chat agent at the limit that failed `itemId`, or no
 * Chat agent without one. */
const backendLists = (resetsAtMs?: number, itemId = "failed-1") =>
	act(() =>
		useAgentAttention.getState().setRecoveryFacts({
			...noFacts,
			...(resetsAtMs !== undefined && {
				chatLimits: { chatty: { agentId: "chatty", terminalEpoch: "interaction-chatty:timeline-1", attentionId: itemId, resetsAtMs } },
			}),
		}),
	);
/** The account's 5-hour window is full, and the agent's model's week too. */
const bothFull = (fiveHourAtMs: number, weekAtMs: number) => {
	calls.launch.mockReturnValue(agentLaunchSelectionFixture({ loaded: true, model: "claude-opus-4-1" }));
	anotherAccount();
	const capturedAtMs = Date.now();
	const { usage: windows } = read("acc-team", 20);
	usage = [
		{
			credentialId: "acc-team",
			usage: {
				...windows,
				fiveHour: { usedPercent: 100, resetsAtMs: fiveHourAtMs, capturedAtMs },
				modelWeekly: [{ model: "Opus", usedPercent: 100, resetsAtMs: weekAtMs, capturedAtMs }],
			},
		},
		read("acc-spare", 10),
	];
};

it("names the backend's reset where the 5-hour window and the model's week are both full (#4740)", async () => {
	const at = Date.now();
	bothFull(at + 2 * HOUR_MS, at + 90 * HOUR_MS);
	failed("usage_limit", {}, agent, true, 15_001);
	// Before the backend lists it, and for one without the list: this app's own.
	expect(await screen.findByText(resetsText(at + 2 * HOUR_MS))).toBeTruthy();
	const before = [screen.getByRole("status").textContent, screen.getAllByRole("button").map((button) => button.textContent)];
	backendLists(at + 90 * HOUR_MS);
	expect(screen.getByText(resetsText(at + 90 * HOUR_MS))).toBeTruthy();
	expect(screen.queryByText(resetsText(at + 2 * HOUR_MS))).toBeNull();
	// The sentence and the ways on stay as they were.
	expect([
		screen.getByRole("status").textContent?.replace(resetsText(at + 90 * HOUR_MS), resetsText(at + 2 * HOUR_MS)),
		screen.getAllByRole("button").map((button) => button.textContent),
	]).toEqual(before);
});

it("keeps the sentence about the model beside the reset the provider reported (#4740)", async () => {
	const at = Date.now();
	calls.launch.mockReturnValue(agentLaunchSelectionFixture({ loaded: true, model: "claude-opus-4-1" }));
	anotherAccount();
	usage = [modelFull("acc-team"), modelFull("acc-spare", 10)];
	failed("usage_limit", {}, agent, true, 15_002);
	await screen.findByText(opusLimit);
	backendLists(at + 30 * HOUR_MS);
	expect(screen.getByText(resetsText(at + 30 * HOUR_MS))).toBeTruthy();
	expect(screen.getByText(opusLimit)).toBeTruthy();
	expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual([
		toSpare,
		t("agents.chat.recovery.chooseAccount"),
		t("agents.chat.recovery.chooseModel"),
	]);
});

it("says the reset the provider reported where no reading knows one (#4740)", async () => {
	const at = Date.now();
	failed("usage_limit", {}, agent, true, 15_003);
	await act(async () => {});
	expect(saysReset()).toBe(false);
	backendLists(at + 3 * HOUR_MS);
	expect(screen.getByText(resetsText(at + 3 * HOUR_MS))).toBeTruthy();
});

it("gives a failure no time the backend lists for another one (#4740)", async () => {
	const at = Date.now();
	bothFull(at + 2 * HOUR_MS, at + 90 * HOUR_MS);
	backendLists(at + 90 * HOUR_MS, "failed-0");
	failed("usage_limit", {}, agent, true, 15_004);
	expect(await screen.findByText(resetsText(at + 2 * HOUR_MS))).toBeTruthy();
	expect(screen.queryByText(resetsText(at + 90 * HOUR_MS))).toBeNull();
});

it("drops the backend's reset once it has passed, and names no other in its place (#4740)", async () => {
	vi.useFakeTimers({ shouldAdvanceTime: true });
	try {
		const at = Date.now();
		bothFull(at + 2 * HOUR_MS, at + 90 * HOUR_MS);
		failed("usage_limit", {}, agent, true, 15_005);
		await screen.findByText(resetsText(at + 2 * HOUR_MS));
		backendLists(at + 60_000);
		expect(screen.getByText(resetsText(at + 60_000))).toBeTruthy();
		await act(async () => void (await vi.advanceTimersByTimeAsync(120_000)));
		expect(saysReset()).toBe(false);
		// The backend's next answer lists it no more.
		backendLists();
		expect(saysReset()).toBe(false);
		// Nor does a view of the same failure that opens later.
		cleanup();
		failed("usage_limit", {}, agent, true, 15_005);
		await act(async () => {});
		expect(saysReset()).toBe(false);
	} finally {
		vi.useRealTimers();
	}
});

it("keeps the reset the backend named while the backend can't be asked (#4740)", async () => {
	const at = Date.now();
	bothFull(at + 2 * HOUR_MS, at + 90 * HOUR_MS);
	failed("usage_limit", {}, agent, true, 15_006);
	await screen.findByText(resetsText(at + 2 * HOUR_MS));
	backendLists(at + 90 * HOUR_MS);
	backendLists();
	expect(screen.getByText(resetsText(at + 90 * HOUR_MS))).toBeTruthy();
	// Its next answer corrects the time.
	backendLists(at + 80 * HOUR_MS);
	expect(screen.getByText(resetsText(at + 80 * HOUR_MS))).toBeTruthy();
	expect(screen.queryByText(resetsText(at + 90 * HOUR_MS))).toBeNull();
});

it.each([
	{ says: "names the failed login", itemId: "failed-moved-1", login: { provider: "claude" as const, credentialId: "acc-team" } },
	{ says: "doesn't", itemId: "failed-moved-2" },
])("drops the reset once the agent runs on another account, where its backend $says (#4740)", async ({ itemId, login }) => {
	const at = Date.now();
	bothFull(at + 2 * HOUR_MS, at + 90 * HOUR_MS);
	useStore.setState({ agents: [agent] });
	const failure = { itemId, createdAtMs: 15_009, reason: "usage_limit" as const, ...(login && { login }) };
	const pool = [
		{ id: "acc-team", name: "Team", dir: "/accounts/claude-team" },
		{ id: "acc-spare", name: "Spare", dir: "/accounts/claude-spare" },
	] as never[];
	const { result, rerender } = renderHook(
		({ on }: { on: string | undefined }) =>
			useFailureLimit({ agentId: "chatty", provider: "claude", currentCredentialId: on, model: "claude-opus-4-1", pool, failure }),
		{ initialProps: { on: "acc-team" as string | undefined } },
	);
	backendLists(at + 90 * HOUR_MS, itemId);
	await waitFor(() => expect(result.current?.resetsAtMs).toBe(at + 90 * HOUR_MS));
	// An account nobody knows is no move.
	rerender({ on: undefined });
	expect(result.current?.resetsAtMs).toBe(at + 90 * HOUR_MS);
	// The backend's last list may still name it.
	rerender({ on: "acc-spare" });
	expect(result.current?.resetsAtMs).toBeUndefined();
	backendLists();
	await act(async () => {});
	expect(result.current?.resetsAtMs).toBeUndefined();
	// So does a move to the provider's default login.
	rerender({ on: "acc-team" });
	expect(result.current?.resetsAtMs).toBe(at + 90 * HOUR_MS);
	act(() => useStore.setState({ agents: [{ ...agent, executionProfile: { kind: "provider_default" } } as never] }));
	rerender({ on: undefined });
	expect(result.current?.resetsAtMs).toBeUndefined();
});

it("drops the reset of an agent that left the default login (#4740)", async () => {
	const at = Date.now();
	bothFull(at + 2 * HOUR_MS, at + 90 * HOUR_MS);
	useStore.setState({ agents: [{ ...agent, executionProfile: { kind: "provider_default" } } as never] });
	const failure = { itemId: "failed-default", createdAtMs: 15_010, reason: "usage_limit" as const };
	const { result, rerender } = renderHook(
		({ on }: { on: string | undefined }) =>
			useFailureLimit({ agentId: "chatty", provider: "claude", currentCredentialId: on, model: "claude-opus-4-1", pool: [], failure }),
		{ initialProps: { on: undefined as string | undefined } },
	);
	backendLists(at + 90 * HOUR_MS, "failed-default");
	expect(result.current?.resetsAtMs).toBe(at + 90 * HOUR_MS);
	act(() => useStore.setState({ agents: [agent] }));
	rerender({ on: "acc-spare" });
	expect(result.current?.resetsAtMs).toBeUndefined();
});

it("takes a login's other ID, shown until the logins are read, for no move (#4740)", async () => {
	const at = Date.now();
	bothFull(at + 2 * HOUR_MS, at + 90 * HOUR_MS);
	const failure = { itemId: "failed-alias", createdAtMs: 15_011, reason: "usage_limit" as const };
	const team = [{ id: "acc-team", name: "Team", dir: "/accounts/claude-team" }] as never[];
	const { result, rerender } = renderHook(
		({ on, pool }: { on: string; pool: never[] }) =>
			useFailureLimit({ agentId: "chatty", provider: "claude", currentCredentialId: on, model: "claude-opus-4-1", pool, failure }),
		{ initialProps: { on: "login-raw", pool: [] as never[] } },
	);
	backendLists(at + 90 * HOUR_MS, "failed-alias");
	rerender({ on: "acc-team", pool: team });
	expect(result.current?.resetsAtMs).toBe(at + 90 * HOUR_MS);
});

it("says no reset of an agent that went on, while its backend's last list still names it (#4740)", async () => {
	const at = Date.now();
	backendLists(at + 3 * HOUR_MS);
	failed("usage_limit", { activeTurn: { turnId: "turn-2" } as never }, agent, true, 15_007);
	await act(async () => {});
	expect(screen.getByText("the line")).toBeTruthy();
	expect(saysReset()).toBe(false);
	cleanup();
	// Its next turn failed for another reason.
	failed("provider_error", {}, agent, true, 15_008);
	await act(async () => {});
	expect(saysReset()).toBe(false);
});

it("says the backend's reset in Work's Chat for the newest failed turn alone (#4740)", async () => {
	const height = vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(600);
	const at = Date.now();
	const fixture = chatComposerSessionFixture("claude");
	const row = fixture.page?.rows[0];
	if (!fixture.page || !row) throw new Error("the fixture has a row");
	const turn = (name: string, sequence: number) => {
		const item = { ...row.item, turnId: `turn-${name}`, clientMessageId: `message-${name}`, createdAtMs: 15_010 + sequence };
		return [
			{ cursor: { ...row.cursor, sequence }, item: { ...item, itemId: `asked-${name}`, body: { type: "message" as const, role: "user" as const, markdown: name } } },
			{ cursor: { ...row.cursor, sequence: sequence + 1 }, item: { ...item, itemId: `failed-${name}`, body: { type: "lifecycle" as const, state: "turn_failed" as const, detail: "usage_limit" } } },
		];
	};
	const latestFailure = { itemId: "failed-newer", createdAtMs: 15_014, reason: "usage_limit" as const, userInput: "newer" };
	const page = { ...fixture.page, rows: [...turn("older", 1), ...turn("newer", 3)], latestFailure };
	calls.session.mockReturnValue({ ...fixture, page });
	render(<TooltipProvider><WorkConversation agent={agent} /></TooltipProvider>);
	await act(async () => {});
	const sentences = () => screen.getAllByText(t("agents.chat.turnFailure.usageLimit"));
	expect(sentences()).toHaveLength(2);
	// Its list is of the older failure still.
	backendLists(at + 2 * HOUR_MS, "failed-older");
	expect(saysReset()).toBe(false);
	backendLists(at + 5 * HOUR_MS, "failed-newer");
	const line = screen.getByText(resetsText(at + 5 * HOUR_MS));
	const [older, newer] = sentences();
	expect((older as HTMLElement).compareDocumentPosition(line) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
	expect((newer as HTMLElement).compareDocumentPosition(line) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
	height.mockRestore();
});

it("names the backend's reset for a terminal agent too where both windows are full (#4740)", async () => {
	const at = Date.now();
	bothFull(at + 2 * HOUR_MS, at + 90 * HOUR_MS);
	limitDialogInTerminal(true, 15_020, at + 90 * HOUR_MS);
	await screen.findByRole("button", { name: toSpare });
	expect(screen.getByText(resetsText(at + 90 * HOUR_MS))).toBeTruthy();
	expect(screen.queryByText(resetsText(at + 2 * HOUR_MS))).toBeNull();
});

it("keeps an unchanged Chat limit's reference when another agent's changes (#4740)", () => {
	const limit = (agentId: string) => ({ agentId, terminalEpoch: "epoch", attentionId: "failed-1", resetsAtMs: 1_000 });
	const { setRecoveryFacts } = useAgentAttention.getState();
	setRecoveryFacts({ ...noFacts, chatLimits: { a: limit("a") } });
	const first = useAgentAttention.getState().chatLimits;
	setRecoveryFacts({ ...noFacts, chatLimits: { a: limit("a") } });
	expect(useAgentAttention.getState().chatLimits).toBe(first);
	setRecoveryFacts({ ...noFacts, chatLimits: { a: limit("a"), b: limit("b") } });
	expect(useAgentAttention.getState().chatLimits.a).toBe(first.a);
});

/** The session of a start its backend closed: one nobody confirmed, or one its
 * host refused (#4817). */
function closedStart(unconfirmed: boolean) {
	const { page } = chatComposerSessionFixture("claude");
	const row = page?.rows[0];
	if (!page || !row) throw new Error("the fixture has a row");
	const at = (sequence: number, body: typeof row.item.body) => ({
		cursor: { ...row.cursor, sequence },
		item: { ...row.item, itemId: `start-${sequence}`, clientMessageId: "message-1", body },
	});
	return {
		page: {
			...page,
			// Its own time: an earlier test answered the failure of another.
			latestFailure: { itemId: "start-2", createdAtMs: 15_030, reason: "provider_error" as const, userInput: "Review the login" },
			rows: [
				at(0, { type: "message", role: "user", markdown: "Review the login" }),
				...(unconfirmed ? [at(1, { type: "error", code: "agent_conversation_turn_unconfirmed", message: DELIVERY_UNCONFIRMED_WORDS })] : []),
				at(2, { type: "lifecycle", state: "turn_failed", detail: "provider_error" }),
			],
		},
	};
}

it("says that a message's delivery is not confirmed, without a failure's colour, and sends it again", async () => {
	const names = () => screen.getAllByRole("button").map((button) => button.textContent);
	failed("provider_error", closedStart(false));
	expect(screen.getByRole("status").textContent).toContain(t("agents.chat.turnFailure.providerError"));
	expect(names()).toContain(t("agents.chat.recovery.goOn"));
	cleanup();
	const sendUnconfirmedAgain = vi.fn(async () => {});
	failed("provider_error", { ...closedStart(true), sendUnconfirmedAgain });
	expect(screen.getByRole("status").textContent).toContain(t("work.conversations.deliveryUnconfirmed"));
	expect(screen.getByRole("status").className).not.toContain("text-status-error");
	expect(document.querySelector('[data-tone="danger"]')).toBeNull();
	expect(screen.getByText(t("agents.chat.turnFailure.sendAgainIfUnanswered"))).toBeTruthy();
	expect(names()).toContain(t("team.notDelivered.sendAgain"));
	expect(names()).not.toContain(t("agents.chat.recovery.goOn"));
	await press(t("team.notDelivered.sendAgain"));
	expect(sendUnconfirmedAgain).toHaveBeenCalledWith("message-1");
});

it("says to write such a message again where the page doesn't hold it", () => {
	const names = () => screen.getAllByRole("button").map((button) => button.textContent);
	const start = closedStart(true);
	failed("provider_error", { page: { ...start.page, rows: start.page.rows.slice(1) } });
	expect(screen.getByText(t("agents.chat.turnFailure.writeAgainIfUnanswered"))).toBeTruthy();
	expect(names()).not.toContain(t("team.notDelivered.sendAgain"));
	expect(names()).not.toContain(t("agents.chat.recovery.goOn"));
});

it("goes on with Claude Code in one press from a Codex terminal, where the backend takes that way (#2857)", async () => {
	const onCodex: Agent = { ...terminal, provider: "codex", credentialId: "acc-codex" };
	const toClaude = t("agents.chat.recovery.goOnWith", { provider: "Claude Code" });
	const claudeHasRoom = () => {
		codexHasRoom();
		usage = [read("acc-team", 10), read("acc-codex", 100)];
	};
	calls.move.mockResolvedValue({ kind: "completed", conversationId: "thread" });
	claudeHasRoom();
	calls.movesAgent.mockResolvedValueOnce(false);
	failedInTerminal("usage_limit", true, 90_001, onCodex);
	await waitFor(() => expect(calls.movesAgent).toHaveBeenLastCalledWith(expect.anything(), "claude", true, false));
	await act(async () => {});
	expect(screen.queryByRole("button", { name: toClaude })).toBeNull();
	cleanup();
	failedInTerminal("usage_limit", true, 90_002, onCodex);
	await screen.findByRole("button", { name: toClaude });
	await press(toClaude);
	expect(calls.move).toHaveBeenCalledExactlyOnceWith("acc-team", { targetProviderId: "claude" });
});
