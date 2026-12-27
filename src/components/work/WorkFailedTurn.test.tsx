// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { WorkAgentAsks } from "@/components/work/WorkAgentAsks";
import { WorkConversationArea } from "@/components/work/WorkConversationArea";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { presentActionError } from "@/lib/agents/chat/actionErrorPresentation";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { chatSignInLabel } from "@/lib/agents/chat/chatSignIn";
import { presentTurnFailure, type TurnFailureReason } from "@/lib/agents/chat/turnFailureReason";
import { t } from "@/lib/i18n";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";

const calls = vi.hoisted(() => ({ session: vi.fn<() => unknown>(), place: vi.fn(async () => true) }));
vi.mock("@/components/agents/chat/useAgentChatSession", () => ({ useAgentChatSession: () => calls.session() }));
vi.mock("@/components/work/useWorkSignInBesideSide", () => ({ useWorkSignInBesideSide: () => ({ open: calls.place }) }));
vi.mock("@/components/work/WorkSignInPanel", () => ({ WorkSignInPanel: () => null }));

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
function failed(reason?: TurnFailureReason, session: Partial<AgentChatSessionView> = {}, shown = agent, workBeside = false) {
	const fixture = chatComposerSessionFixture("claude");
	const latestFailure = reason
		? { itemId: "failed-1", createdAtMs: 5, reason, userInput: "Review the login" }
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
			<WorkAgentAsks agent={shown} workBeside={workBeside} line={<p>the line</p>} />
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
	useStore.setState({
		projects: [{ id: "p-api", name: "api", path: "/app", kind: "local" }] as never,
		agents: [agent],
		accounts: [{ id: "acc-team", provider: "claude", name: "Team", dir: "/accounts/claude-team" }],
	});
});
afterEach(() => {
	cleanup();
	useStore.setState({ projects: [], agents: [], accounts: [], sshHosts: [] });
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	useWorkSideStore.setState({ byRow: new Map() });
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

it("keeps the reason alone while the agent's work shows the ways on beside it", () => {
	failed("authentication_failed", {}, agent, true);
	expect(screen.getByRole("status").textContent).toBe(t("agents.chat.turnFailure.authenticationFailed"));
	expect(screen.queryAllByRole("button")).toEqual([]);
	cleanup();
	failed("authentication_failed");
	expect(screen.getAllByRole("button")).toHaveLength(3);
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

it("shows the pane's own notice, not an older failure, while a message waits for the agent to start", () => {
	const wait = { attentionId: "wait-1", kind: "resume" } as never;
	failed("usage_limit", { runtimeWait: wait });
	expect(screen.queryByText(t("agents.chat.turnFailure.usageLimit"))).toBeNull();
	expect(screen.getByRole("button", { name: t("agents.chat.resumeSession") })).toBeTruthy();
});

it("keeps the line while the session holds no reason, or works again", () => {
	failed();
	expect(screen.getByText("the line")).toBeTruthy();
	cleanup();
	failed("usage_limit", { activeTurn: { turnId: "turn-2" } as never });
	expect(screen.getByText("the line")).toBeTruthy();
});
