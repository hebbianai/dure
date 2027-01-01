// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { type ReactNode, StrictMode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import type { AgentAccountPort } from "@/components/agents/useAgentAccountSwitch";
import { WorkAccount } from "@/components/work/WorkAccount";
import { WorkConversation } from "@/components/work/WorkConversation";
import { WorkConversationArea } from "@/components/work/WorkConversationArea";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentRemovalDialogSnapshot, closeAgentRemovalDialog } from "@/lib/agents/agentRemovalDialog";
import { observeAgentRuntimeRepair } from "@/lib/agents/agentRuntimeTransitionAction";
import { clearLoginIdentityCache, rereadLoginIdentity } from "@/lib/agents/loginIdentity";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { t } from "@/lib/i18n";
import { createDureAgentRuntimeClient } from "@/lib/ipc/dureAgentRuntime";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";
import { agentFixture, managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { agentRuntimeBackendEnvelope, agentRuntimeProjectionContext } from "@/test/dureAgentRuntimeFixtures";
import type { Agent } from "@/types";

const calls = vi.hoisted(() => ({
	exit: (_code: number) => {},
	local: vi.fn(),
	end: vi.fn(),
	signedIn: vi.fn(),
	space: vi.fn(),
	toast: vi.fn(),
	port: undefined as AgentAccountPort | undefined,
	reveal: vi.fn(),
	session: vi.fn<() => AgentChatSessionView>(),
	identity: vi.fn(),
	remote: vi.fn(),
}));
vi.mock("@/lib/hmux/remote/remoteHmuxTerminalSession", () => ({ createRemoteHmuxShellSession: calls.remote }));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	accountLoginIdentity: calls.identity,
}));
vi.mock("@/lib/workspace/dock/standaloneShellTerminal", () => ({ createHmuxStandaloneShellSession: calls.local }));
vi.mock("@/lib/ipc/hmux", async (original) => {
	const actual = await original<typeof import("@/lib/ipc/hmux")>();
	return { ...actual, hmux: { ...actual.hmux, terminateStandalone: calls.end } };
});
vi.mock("@/lib/agents/nextUpNavigation", async (original) => ({
	...(await original<typeof import("@/lib/agents/nextUpNavigation")>()),
	revealAgent: calls.reveal,
}));
vi.mock("@/lib/toast", async (original) => ({
	...(await original<typeof import("@/lib/toast")>()),
	showErrorToast: calls.toast,
}));
vi.mock("@/lib/agents/providerSignIn", () => ({ noteProviderSignedIn: calls.signedIn, openProviderSignIn: calls.space }));
vi.mock("@/components/agents/useAgentAccountSwitch", () => ({
	useAgentAccountSwitch: ({ port }: { port: AgentAccountPort }) => {
		calls.port = port;
		return { switcher: {} };
	},
}));
vi.mock("@/components/agents/AgentCredentialSwitcher", () => ({ AgentCredentialSwitcher: () => null }));
vi.mock("@/components/agents/chat/useAgentChatSession", () => ({ useAgentChatSession: () => calls.session() }));
vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: ({ sessionId, onHmuxSessionExit }: {
		sessionId: string; onHmuxSessionExit?: (receipt: { exitCode: number }) => void;
	}) => {
		calls.exit = (exitCode) => onHmuxSessionExit?.({ exitCode });
		return <div>{sessionId}</div>;
	},
}));

const ended = managedAgentFixture({
	id: "ended", name: "ended", provider: "claude", projectId: "p-api", sessionId: "s-ended",
	conversationId: "conv-ended", worktreePath: "/app",
	credentialId: "acc-team",
	runtimeBinding: managedBindingFixture({ sessionId: "s-ended", workspaceId: "ws-ended" }),
});
const chatty = agentFixture({
	id: "chatty", name: "chatty", provider: "claude", projectId: "p-api", sessionId: "s-chatty",
	credentialId: "acc-team",
	interactionProfile: {
		schemaVersion: 1, kind: "structured_protocol", backendProfileId: "local", interactionSessionId: "interaction-chatty",
	},
});
const shell = { created: { sessionId: "login-1", workspaceId: "ws-login" }, binding: {} };
const show = (agent: Agent, inWork = true) => {
	const conversation = <section><WorkConversation agent={agent} /></section>;
	return render(
		<StrictMode>
			<TooltipProvider>
				{inWork ? <Column>{conversation}</Column> : conversation}
			</TooltipProvider>
		</StrictMode>,
	);
};
/** A column that draws the side panel its store says is open, or one that
 * `dialog` opens until it is put away, as Work's own does. */
function Column({ dialog, children }: { dialog?: string; children?: ReactNode }) {
	const side = useWorkSideStore((state) => state.byRow.get("row"));
	const sideOpen = !!side?.open || (!!dialog && side?.dismissedDialog !== dialog);
	return <WorkConversationArea rowKey="row" sideOpen={sideOpen} dialog={dialog}>{children}</WorkConversationArea>;
}
const signInButton = (name = t("agents.chat.recovery.signIn")) => screen.findByRole("button", { name });

function showChatToRepair() {
	const fixture = chatComposerSessionFixture("claude");
	calls.session.mockReturnValue({
		...fixture,
		draftIdentity: { agentId: "chatty", backendProfileId: "local", interactionSessionId: "interaction-chatty" },
	});
	useStore.setState({
		agentRuntimeRepair: {
			chatty: {
				operationId: crypto.randomUUID(), failureKind: "credential_stale", providerCode: "auth",
				change: "settings", routeAuthority: testDureBackendRouteAuthority("backend-1", "generation-1"),
			},
		},
	});
	show(chatty);
}

beforeEach(() => {
	useStore.setState({
		projects: [{ id: "p-api", name: "api", path: "/app", kind: "local" }] as never,
		agents: [ended, chatty],
		accounts: [{ id: "acc-team", provider: "claude", name: "Team", dir: "/accounts/claude-team" }],
		hmuxSessionMetadata: {
			[hmuxSessionMetadataKey("ws-ended", "s-ended")]: { failure: { code: "provider_exited_at_sign_in", occurredUnixMs: String(Date.now()) } },
		} as never,
		agentRuntimeRepair: {},
	});
	useAgentAttention.setState({ displayStates: { ended: "exited" } });
	calls.local.mockResolvedValue(shell);
	calls.end.mockResolvedValue(undefined);
	calls.identity.mockResolvedValue({ status: "unauthenticated" });
	rereadLoginIdentity("claude", "/accounts/claude-team");
	calls.signedIn.mockImplementation((provider, account) => clearLoginIdentityCache(provider, account?.dir));
});
afterEach(() => {
	cleanup();
	useStore.setState({ projects: [], agents: [], accounts: [], hmuxSessionMetadata: {}, agentRuntimeRepair: {} });
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	useWorkSideStore.setState({ byRow: new Map() });
	vi.resetAllMocks();
});

it("signs an ended agent's own login in beside its conversation, and opens no Space (#4173)", async () => {
	show(ended);
	fireEvent.click(await signInButton());
	const terminal = await screen.findByText("login-1");
	expect(terminal.closest("aside")).not.toBeNull();
	expect(terminal.closest("section")).toBeNull();
	expect(JSON.stringify(calls.local.mock.calls)).toContain("/accounts/claude-team");
	expect(calls.reveal).not.toHaveBeenCalled();
	act(() => calls.exit(1));
	expect(screen.getByText("login-1")).toBeTruthy();
	act(() => calls.exit(0));
	expect(screen.queryByText("login-1")).toBeNull();
	expect(calls.end).toHaveBeenCalledExactlyOnceWith("login-1", "ws-login");
	expect(calls.toast).not.toHaveBeenCalled();
});

it("leaves the sign-in to the agent's pane where Work has no place for it or can't tell the login", async () => {
	const view = show(ended, false);
	fireEvent.click(await signInButton());
	expect(calls.reveal).toHaveBeenCalledExactlyOnceWith("ended");
	view.unmount();
	useStore.setState({ accounts: [] });
	show(ended);
	fireEvent.click(await signInButton());
	expect(calls.reveal).toHaveBeenCalledTimes(2);
	expect(calls.local).not.toHaveBeenCalled();
});

it("opens the named writer in Work and offers to remove only the superseded Chat", async () => {
	const conversationHolder = { agentId: "writer", name: "backend-name" };
	const projection = {
		schemaVersion: 1,
		agentId: chatty.id,
		projectionContext: agentRuntimeProjectionContext(chatty.id),
		providerConversationRef: "conversation-1",
	};
	const wire = agentRuntimeBackendEnvelope({ agentId: chatty.id });
	const invokeCommand = vi.fn()
		.mockResolvedValueOnce({ ...wire, result: {
			...projection, state: "transitioning", stage: "source_stopped", operationId: "wake-1",
			targetInteractionProfile: "structured_protocol", targetExecutionProfile: { kind: "provider_default" },
			journalRevision: 2, deferredTarget: { state: "requested" },
			conversationHolderSessionId: "session-held", conversationHolder,
		} })
		.mockResolvedValueOnce({ ...wire, result: {
			...projection, state: "closed", stage: "stopped", operationId: "stop-1",
			closedBy: "runtime_stop", supersededBy: conversationHolder,
			source: { selectionRevision: 1, interactionProfile: "structured_protocol", launchSelection: { permissionMode: "default" } },
		} });
	const client = createDureAgentRuntimeClient({ invokeCommand });
	const inspect = async () => {
		const observed = await client.inspect(chatty.id);
		act(() => observeAgentRuntimeRepair(chatty.id, observed));
	};
	const writer = managedAgentFixture({
		id: conversationHolder.agentId, name: conversationHolder.name, displayName: "Release notes",
		sessionId: "session-held", runtimeBinding: managedBindingFixture({ sessionId: "session-held" }),
	});
	useStore.setState({ agents: [chatty, writer] });
	const session = chatComposerSessionFixture("claude");
	calls.session.mockReturnValue({
		...session,
		draftIdentity: { agentId: chatty.id, backendProfileId: "local", interactionSessionId: "interaction-chatty" },
	});
	const open = () => screen.getByRole("button", { name: t("work.recoveryRisk.openAgent", { name: writer.displayName! }) });
	try {
		await inspect();
		show(chatty);
		expect(screen.queryByRole("button", { name: t("common.remove") })).toBeNull();
		fireEvent.click(open());
		expect(useWorkConversationStore.getState().selected).toBe("local\nwriter");
		await inspect();
		expect(screen.getByText(t("terminal.recovery.continuesBody", { name: writer.displayName! }))).toBeTruthy();
		expect(open()).toBeTruthy();
		expect(screen.queryByRole("textbox")).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("common.remove") }));
		expect(agentRemovalDialogSnapshot()?.agent.id).toBe(chatty.id);
		expect(session.resumeProvider).not.toHaveBeenCalled();
	} finally {
		const request = agentRemovalDialogSnapshot();
		if (request) closeAgentRemovalDialog(request.requestId);
		useWorkConversationStore.setState(useWorkConversationStore.getInitialState(), true);
	}
});

it("offers a Chat agent's sign-in in Work, and Resume once it has started", async () => {
	showChatToRepair();
	fireEvent.click(await signInButton(t("agents.chat.recovery.signInTo", { account: "Team" })));
	expect((await screen.findByText("login-1")).closest("aside")).not.toBeNull();
	await waitFor(() => expect(screen.getByRole("button", { name: t("agents.chat.resumeSession") })).toBeTruthy());
	expect(calls.reveal).not.toHaveBeenCalled();
});

it("signs in the account a failed switch was moving to beside the conversation", async () => {
	const [team] = useStore.getState().accounts;
	render(<Column><section><WorkAccount agent={ended} /></section></Column>);
	act(() => calls.port?.signIn?.(team!));
	expect((await screen.findByText("login-1")).closest("aside")).not.toBeNull();
	expect(JSON.stringify(calls.local.mock.calls)).toContain("/accounts/claude-team");
	expect(calls.signedIn).not.toHaveBeenCalled();
	act(() => calls.exit(0));
	expect(calls.signedIn).toHaveBeenCalledExactlyOnceWith("claude", team);
	expect(screen.queryByText("login-1")).toBeNull();
	expect(calls.space).not.toHaveBeenCalled();
});

it("shows the sign-in in the side panel's place, and the panel again once it ends", async () => {
	const side = () => useWorkSideStore.getState().byRow.get("row");
	const aside = () => screen.getByText("login-1").closest("aside");
	act(() => useWorkSideStore.getState().openTab("row", "about"));
	const { rerender } = render(<Column><WorkAccount agent={ended} /></Column>);
	const [team] = useStore.getState().accounts;
	const signIn = () => act(() => calls.port?.signIn?.(team!));
	signIn();
	await screen.findByText("login-1");
	expect(side()?.open).toBe(false);
	// What asked for it goes away with the panel; the sign-in goes on.
	rerender(<Column><WorkAccount agent={ended} /></Column>);
	act(() => useWorkSideStore.getState().openTab("row", "work"));
	expect(aside()?.classList.contains("hidden")).toBe(true);
	signIn();
	expect(aside()?.classList.contains("hidden")).toBe(false);
	expect(calls.local).toHaveBeenCalledOnce();
	act(() => calls.exit(0));
	expect(side()).toEqual({ open: true, tab: "work" });
	expect(calls.end).toHaveBeenCalledOnce();
});

it("ends a sign-in for another login's, and one that is still asked for goes on", async () => {
	const [team] = useStore.getState().accounts;
	const spare = { ...team!, id: "acc-spare", name: "Spare", dir: "/accounts/claude-spare" };
	const { rerender } = render(<Column><WorkAccount agent={ended} /></Column>);
	act(() => calls.port?.signIn?.(team!));
	await screen.findByText("login-1");
	const { port } = calls;
	rerender(<Column>{null}</Column>);
	expect(screen.getByText("login-1")).toBeTruthy();
	calls.local.mockResolvedValue({ ...shell, created: { sessionId: "login-2", workspaceId: "ws-login" } });
	act(() => port?.signIn?.(spare));
	expect(await screen.findByText("login-2")).toBeTruthy();
	expect(calls.end).toHaveBeenCalledExactlyOnceWith("login-1", "ws-login");
	act(() => calls.exit(0));
	expect(calls.signedIn).toHaveBeenCalledExactlyOnceWith("claude", spare);
});

it("still offers a Chat agent's sign-in when its terminal did not open", async () => {
	calls.local.mockRejectedValue(new Error("no shell"));
	showChatToRepair();
	const name = t("agents.chat.recovery.signInTo", { account: "Team" });
	fireEvent.click(await signInButton(name));
	await waitFor(() => expect(calls.toast).toHaveBeenCalledOnce());
	expect(screen.getByRole("button", { name })).toBeTruthy();
});

it("says nothing of a terminal that only took longer to end, and says it of one that did not", async () => {
	const [team] = useStore.getState().accounts;
	render(<Column><WorkAccount agent={ended} /></Column>);
	const openAndClose = async () => {
		act(() => calls.port?.signIn?.(team!));
		await screen.findByText("login-1");
		fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
	};
	const pending = new Error("session_checkout_close_pending");
	calls.end.mockRejectedValueOnce(pending).mockRejectedValueOnce(pending).mockRejectedValueOnce(pending);
	await openAndClose();
	await waitFor(() => expect(calls.end).toHaveBeenCalledTimes(4));
	expect(calls.toast).not.toHaveBeenCalled();
	calls.end.mockRejectedValue(new Error("no backend"));
	await openAndClose();
	await waitFor(() => expect(calls.toast).toHaveBeenCalledExactlyOnceWith(t("terminal.failure.unavailable")));
	expect(calls.end).toHaveBeenCalledTimes(10);
});

it("offers Resume again when the sign-in that still runs is asked for again", async () => {
	showChatToRepair();
	const name = t("agents.chat.recovery.signInTo", { account: "Team" });
	fireEvent.click(await signInButton(name));
	await screen.findByRole("button", { name: t("agents.chat.resumeSession") });
	// Resumed too early, it failed on the same login.
	const { chatty: repair } = useStore.getState().agentRuntimeRepair;
	act(() => useStore.setState({ agentRuntimeRepair: { chatty: { ...repair!, operationId: crypto.randomUUID() } } }));
	fireEvent.click(await signInButton(name));
	expect(await screen.findByRole("button", { name: t("agents.chat.resumeSession") })).toBeTruthy();
	expect(calls.local).toHaveBeenCalledOnce();
});

it("takes the place of a panel the agent's question opened, and one that comes later stands in front", async () => {
	const aside = () => screen.getByText("login-1").closest("aside")!;
	const [team] = useStore.getState().accounts;
	const column = (dialog?: string) => <Column dialog={dialog}><WorkAccount agent={ended} /></Column>;
	const { rerender } = render(column("first"));
	act(() => calls.port?.signIn?.(team!));
	await screen.findByText("login-1");
	expect(aside().classList.contains("hidden")).toBe(false);
	rerender(column("second"));
	expect(aside().classList.contains("hidden")).toBe(true);
	rerender(column());
	expect(aside().classList.contains("hidden")).toBe(false);
});

it("gives the panel back when the column goes away with its sign-in", async () => {
	const [team] = useStore.getState().accounts;
	act(() => useWorkSideStore.getState().openTab("row", "about"));
	const { unmount } = render(<StrictMode><Column><WorkAccount agent={ended} /></Column></StrictMode>);
	act(() => calls.port?.signIn?.(team!));
	await screen.findByText("login-1");
	expect(useWorkSideStore.getState().byRow.get("row")?.open).toBe(false);
	unmount();
	expect(useWorkSideStore.getState().byRow.get("row")).toEqual({ open: true, tab: "about" });
	expect(calls.end).toHaveBeenCalledExactlyOnceWith("login-1", "ws-login");
});

it("offers the sign-in until one to the login worked, and then the Resume alone", async () => {
	show(ended);
	fireEvent.click(await signInButton());
	const aside = (await screen.findByText("login-1")).closest("aside")!;
	expect(aside.getAttribute("aria-label")).toBe(t("common.loginWithName", { provider: "Claude Code", name: "Team" }));
	act(() => calls.exit(0));
	const resume = () => screen.findByRole("button", { name: t("terminal.recovery.resume") });
	expect(await resume()).toBeTruthy();
	expect(screen.queryByRole("button", { name: t("agents.chat.recovery.signIn") })).toBeNull();
	expect(calls.signedIn).toHaveBeenCalledExactlyOnceWith("claude", useStore.getState().accounts[0]);
});

it("signs a server's login in on that server, and not as this computer's", async () => {
	const binding = managedBindingFixture({ sessionId: "s-ended", workspaceId: "ws-ended", source: "ssh", hostId: "host-1" } as never);
	const remote = { ...ended, credentialId: undefined, runtimeBinding: binding } as Agent;
	useStore.setState({
		agents: [remote],
		projects: [{ id: "p-api", name: "api", path: "/app", kind: "ssh", sshHostId: "host-1" }] as never,
		sshHosts: [{ id: "host-1", name: "Build box" }] as never,
	});
	calls.remote.mockResolvedValue({ session: { sessionId: "login-there" }, binding: {}, depart: calls.end });
	show(remote);
	fireEvent.click(await signInButton());
	await screen.findByText("login-there");
	expect(calls.remote).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ hostId: "host-1" }));
	act(() => calls.exit(0));
	await waitFor(() => expect(screen.queryByRole("button", { name: t("agents.chat.recovery.signIn") })).toBeNull());
	expect(calls.signedIn).not.toHaveBeenCalled();
	expect(calls.local).not.toHaveBeenCalled();
	useStore.setState({ sshHosts: [] });
});
