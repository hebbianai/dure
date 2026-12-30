// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentProviderMoveDialogHost } from "@/components/agents/AgentProviderMoveDialogHost";
import {
	ContextMenu,
	ContextMenuContent,
	ContextMenuTrigger,
} from "@/components/ui/context-menu";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { WorkGoOnWithItem } from "@/components/work/WorkGoOnWithItem";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { AccountSwitchFailure } from "@/lib/agents/accountSwitchFailure";
import { closeAgentProviderMoveQuestion } from "@/lib/agents/agentProviderMoveRequest";
import { t } from "@/lib/i18n";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import { agentFixture, managedAgentFixture } from "@/test/agentFixtures";
import { agentLaunchSelectionFixture } from "@/test/agentLaunchSelectionFixture";
import type { AccountProfile, Agent } from "@/types";

const calls = vi.hoisted(() => ({
	registry: vi.fn<() => unknown>(),
	move: vi.fn(),
	moves: vi.fn(async (_profile: string, _target: string, _terminal: boolean, _atRest?: boolean): Promise<boolean | undefined> => true),
	keeps: vi.fn(async (_profile: string | undefined): Promise<boolean> => false),
	launch: vi.fn<() => unknown>(),
	toast: vi.fn(),
	error: vi.fn(),
	authorize: vi.fn(async (_command: string, _args: unknown): Promise<unknown> => "permit-1"),
	mainWindow: vi.fn(() => true),
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
	...(await original<object>()),
	invoke: calls.authorize,
}));
vi.mock("@/lib/workspace/window/windows", async (original) => ({
	...(await original<typeof import("@/lib/workspace/window/windows")>()),
	isMainWindow: calls.mainWindow,
}));
vi.mock("@/lib/agents/agentCredentialPort", () => ({ agentCredentialPort: () => ({ switch: calls.move }) }));
vi.mock("@/lib/agents/providerMove", async (original) => ({
	...(await original<typeof import("@/lib/agents/providerMove")>()),
	backendMovesAgent: calls.moves,
}));
vi.mock("@/lib/agents/agentRuntimeAtRest", async (original) => ({
	...(await original<typeof import("@/lib/agents/agentRuntimeAtRest")>()),
	backendKeepsProviderMove: calls.keeps,
}));
vi.mock("@/lib/toast", async (original) => ({
	...(await original<typeof import("@/lib/toast")>()),
	showToast: calls.toast,
	showErrorToast: calls.error,
}));
vi.mock("@/components/work/useWorkLaunchSelection", () => ({
	useWorkLaunchSelection: () => ({ launch: calls.launch(), accounts, project: undefined, busy: false }),
}));
vi.mock("@/lib/agents/backendLoginRegistry", async (original) => ({
	...(await original<typeof import("@/lib/agents/backendLoginRegistry")>()),
	useBackendLogins: () => ({ registry: calls.registry(), loading: false, failed: false, observing: false, retry: () => {} }),
}));
vi.mock("@/components/usage/useAccountUsageReport", () => ({ useAccountUsageReport: () => null }));

const accounts = [
	{ id: "acc-team", name: "Team", provider: "claude", dir: "/team" },
	{ id: "codex-work", name: "Codex work", provider: "codex", dir: "/codex-work" },
	{ id: "codex-other", name: "Codex other", provider: "codex", dir: "/codex-other" },
] as AccountProfile[];

const chat = agentFixture({
	id: "chatty",
	provider: "claude",
	credentialId: "acc-team",
	interactionProfile: {
		schemaVersion: 1,
		kind: "structured_protocol",
		backendProfileId: "local",
		interactionSessionId: "interaction-chatty",
	},
});
const GO_ON = t("agents.chat.recovery.goOnWith", { provider: "Codex" });

function titleMenu(agent: Agent = chat) {
	render(
		<>
			<DropdownMenu defaultOpen>
				<DropdownMenuTrigger>Docs</DropdownMenuTrigger>
				<DropdownMenuContent>
					<WorkGoOnWithItem agent={agent} dropdown />
				</DropdownMenuContent>
			</DropdownMenu>
			<AgentProviderMoveDialogHost />
		</>,
	);
}
async function choose(login: string) {
	fireEvent.click(await screen.findByRole("menuitem", { name: GO_ON }));
	fireEvent.click(await screen.findByRole("menuitem", { name: new RegExp(login) }));
}
const busyAt = (revision: number) =>
	new DureAgentRuntimeSourceActiveError(
		new DureBackendRequestError("agent_runtime_source_busy", "source busy", { kind: "operation", disposition: "retry_same" }),
		revision,
	);

beforeEach(() => {
	calls.launch.mockReturnValue(agentLaunchSelectionFixture({ loaded: true, permissionMode: "default" }));
	calls.registry.mockReturnValue(undefined);
	calls.moves.mockResolvedValue(true);
	calls.move.mockResolvedValue({ kind: "completed", conversationId: null });
	useStore.setState({ accounts, agents: [chat], projects: [], sshHosts: [] });
});
afterEach(() => {
	cleanup();
	closeAgentProviderMoveQuestion();
	vi.clearAllMocks();
});

describe("Go on with another provider, in a Work menu (#2857)", () => {
	it("shows the provider and its logins, and moves the agent to the chosen one", async () => {
		titleMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: GO_ON }));
		expect(await screen.findByRole("menuitem", { name: /Codex work/ })).toBeTruthy();
		expect(screen.queryByRole("menuitem", { name: /Team/ })).toBeNull();
		expect(calls.move).not.toHaveBeenCalled();
		fireEvent.click(screen.getByRole("menuitem", { name: /Codex other/ }));
		await waitFor(() => expect(calls.move).toHaveBeenCalledExactlyOnceWith("codex-other", { targetProviderId: "codex" }));
		// It asks the backend whether such a move starts no turn.
		expect(calls.moves).toHaveBeenCalledWith("local", "codex", false, true);
	});

	it("moves a terminal agent as a terminal", async () => {
		const terminal = managedAgentFixture({ id: "term", provider: "codex", credentialId: "codex-work" });
		useStore.setState({ agents: [terminal] });
		titleMenu(terminal);
		fireEvent.click(await screen.findByRole("menuitem", { name: t("agents.chat.recovery.goOnWith", { provider: "Claude Code" }) }));
		fireEvent.click(await screen.findByRole("menuitem", { name: /Team/ }));
		await waitFor(() => expect(calls.move).toHaveBeenCalledExactlyOnceWith("acc-team", { targetProviderId: "claude" }));
		expect(calls.moves).toHaveBeenCalledWith("local", "claude", true, true);
	});

	it("is in the row's menu too", async () => {
		render(
			<ContextMenu>
				<ContextMenuTrigger>row</ContextMenuTrigger>
				<ContextMenuContent>
					<WorkGoOnWithItem agent={chat} dropdown={false} />
				</ContextMenuContent>
			</ContextMenu>,
		);
		fireEvent.contextMenu(screen.getByText("row"));
		await choose("Codex work");
		await waitFor(() => expect(calls.move).toHaveBeenCalledExactlyOnceWith("codex-work", { targetProviderId: "codex" }));
	});

	it.each([
		["a backend that can't be read", chat, "default", undefined],
		["a terminal Dure doesn't run", agentFixture({ id: "term", provider: "claude" }), "default", true],
		["a provider none can take over from", { ...chat, provider: "gemini" as const }, "default", true],
	])("isn't offered for %s", async (_name, agent, permissionMode, moves) => {
		calls.launch.mockReturnValue(agentLaunchSelectionFixture({ loaded: true, permissionMode: permissionMode as never }));
		calls.moves.mockResolvedValue(moves);
		titleMenu(agent);
		await new Promise((done) => setTimeout(done, 0));
		expect(screen.queryByRole("menuitem")).toBeNull();
	});

	it.each([
		["leave Plan", "plan", true, "agents.move.leavePlanFirst"],
		["update Dure where it would start a turn", "default", false, "agents.move.updateHereFirst"],
	] as const)("stays shown and says to %s first", async (_name, permissionMode, moves, reason) => {
		calls.launch.mockReturnValue(agentLaunchSelectionFixture({ loaded: true, permissionMode }));
		calls.moves.mockResolvedValue(moves);
		titleMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: GO_ON }));
		expect(await screen.findByText(t(reason, { provider: "Codex" }))).toBeTruthy();
		const login = screen.getByRole("menuitem", { name: /Codex work/ });
		expect(login.getAttribute("aria-disabled")).toBe("true");
		fireEvent.click(login);
		await new Promise((done) => setTimeout(done, 0));
		expect(calls.move).not.toHaveBeenCalled();
	});

	it("names the server whose Dure is too old", async () => {
		const remote = agentFixture({
			...chat,
			interactionProfile: { ...chat.interactionProfile, backendProfileId: "build-box" } as never,
		});
		useStore.setState({ agents: [remote] });
		calls.registry.mockReturnValue({
			profiles: [{ schemaVersion: 1, providerId: "codex", referenceId: "codex-work", credentialGeneration: "one" }],
			policy: null,
		});
		calls.moves.mockResolvedValue(false);
		titleMenu(remote);
		fireEvent.click(await screen.findByRole("menuitem", { name: GO_ON }));
		expect(await screen.findByText(t("agents.move.updateServerFirst", { provider: "Codex", host: "build-box" }))).toBeTruthy();
	});

	it("names the recovery group that keeps the agent off a login", async () => {
		calls.registry.mockReturnValue({ profiles: [], policy: { groups: [{ name: "Team", accounts: ["codex-work"] }] } });
		titleMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: GO_ON }));
		const kept = await screen.findByRole("menuitem", { name: /Codex work/ });
		expect(kept.getAttribute("aria-disabled")).toBe("true");
		expect(kept.textContent).toContain(t("agents.recovery.notInGroupWith", { target: "Codex work", source: "Team" }));
	});

	it("asks before it stops work, and cancelling leaves the agent as it is", async () => {
		calls.move.mockRejectedValueOnce(busyAt(7));
		titleMenu();
		await choose("Codex work");
		const dialog = await screen.findByRole("dialog");
		expect(within(dialog).getByText(t("agents.move.ask", { provider: "Codex" }))).toBeTruthy();
		fireEvent.click(within(dialog).getByRole("button", { name: t("common.cancel") }));
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		expect(calls.move).toHaveBeenCalledOnce();
		expect(calls.error).not.toHaveBeenCalled();
	});

	it("stops the work the person agreed to stop, once", async () => {
		calls.move.mockRejectedValueOnce(busyAt(7));
		titleMenu();
		await choose("Codex work");
		fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: t("agents.move.stopNow") }));
		await waitFor(() => expect(calls.move).toHaveBeenCalledTimes(2));
		expect(calls.move).toHaveBeenLastCalledWith("codex-work", { targetProviderId: "codex", stopAtRevision: 7 });
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	const notAllowed = () =>
		new DureBackendRequestError("project_accounts_not_allowed", "not one of them", { kind: "operation", disposition: "terminal" });
	const goOnThere = t("agents.projectAccounts.goOnWithButton", { provider: "Codex", account: "Codex work" });

	it("waits for the turn's end where the backend keeps the move", async () => {
		calls.keeps.mockResolvedValueOnce(true);
		calls.move.mockRejectedValueOnce(busyAt(7)).mockResolvedValueOnce({ kind: "scheduled", conversationId: null });
		titleMenu();
		await choose("Codex work");
		fireEvent.click(await screen.findByRole("button", { name: t("agents.move.whenIdle") }));
		await waitFor(() => expect(calls.toast).toHaveBeenCalledWith(t("agents.move.waits", { provider: "Codex" })));
		// It names no stop: nothing ends the agent's work.
		expect(calls.move).toHaveBeenLastCalledWith("codex-work", { targetProviderId: "codex", whenIdle: true });
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	it("offers no second wait for one that couldn't be kept, and stops the work only when asked", async () => {
		calls.keeps.mockResolvedValueOnce(true);
		calls.move.mockRejectedValueOnce(busyAt(7)).mockRejectedValueOnce(busyAt(8));
		titleMenu();
		await choose("Codex work");
		fireEvent.click(await screen.findByRole("button", { name: t("agents.move.whenIdle") }));
		await waitFor(() => expect(calls.move).toHaveBeenCalledTimes(2));
		const stop = await screen.findByRole("button", { name: t("agents.move.stopNow") });
		expect(screen.queryByRole("button", { name: t("agents.move.whenIdle") })).toBeNull();
		fireEvent.click(stop);
		await waitFor(() =>
			expect(calls.move).toHaveBeenLastCalledWith("codex-work", { targetProviderId: "codex", stopAtRevision: 8 }),
		);
	});

	it("offers no wait where the backend keeps none", async () => {
		calls.move.mockRejectedValueOnce(busyAt(7));
		titleMenu();
		await choose("Codex work");
		await screen.findByRole("dialog");
		expect(screen.queryByRole("button", { name: t("agents.move.whenIdle") })).toBeNull();
	});

	it("asks before it leaves the project's accounts, and again before it stops work", async () => {
		useStore.setState({ projects: [{ id: chat.projectId, name: "Docs site", path: "/docs" }] as never });
		calls.move.mockRejectedValueOnce(notAllowed()).mockRejectedValueOnce(busyAt(7));
		titleMenu();
		await choose("Codex work");
		const question = await screen.findByRole("dialog");
		expect(question.textContent).toContain(
			t("agents.projectAccounts.switchConfirm", { account: "Codex work", project: "Docs site", agent: agentDisplayName(chat) }),
		);
		expect(calls.move).toHaveBeenCalledOnce();
		expect(calls.authorize).not.toHaveBeenCalled();
		fireEvent.click(within(question).getByRole("button", { name: goOnThere }));
		const stop = await screen.findByRole("button", { name: t("agents.move.stopNow") });
		expect(calls.authorize).toHaveBeenLastCalledWith("project_accounts_allow_manual_move", {
			agentId: "chatty",
			target: { kind: "account", providerId: "codex", accountId: "codex-work" },
		});
		calls.authorize.mockResolvedValueOnce("permit-2");
		fireEvent.click(stop);
		// Each try takes a permission of its own: one is good for one move.
		await waitFor(() =>
			expect(calls.move).toHaveBeenLastCalledWith("codex-work", {
				targetProviderId: "codex",
				stopAtRevision: 7,
				projectAccountsOverride: { kind: "local_permit", token: "permit-2" },
			}),
		);
		expect(calls.move).toHaveBeenCalledTimes(3);
		expect(calls.error).not.toHaveBeenCalled();
	});

	it("leaves the agent as it is when its person keeps to the project's accounts", async () => {
		calls.move.mockRejectedValueOnce(notAllowed());
		titleMenu();
		await choose("Codex work");
		fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: t("common.cancel") }));
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		expect(calls.move).toHaveBeenCalledOnce();
		expect(calls.authorize).not.toHaveBeenCalled();
		expect(calls.error).not.toHaveBeenCalled();
	});

	it("says where such a move can be made from another window", async () => {
		calls.mainWindow.mockReturnValueOnce(false);
		calls.move.mockRejectedValueOnce(notAllowed());
		titleMenu();
		await choose("Codex work");
		await waitFor(() => expect(calls.error).toHaveBeenCalledExactlyOnceWith(expect.stringContaining(t("agents.projectAccounts.mainWindowOnly"))));
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	it("asks before this computer takes the place of another on the agent's server", async () => {
		calls.move
			.mockRejectedValueOnce(notAllowed())
			.mockRejectedValueOnce(new DureBackendRequestError("project_accounts_other_app", "another app", { kind: "operation", disposition: "terminal" }));
		titleMenu();
		await choose("Codex work");
		fireEvent.click(await screen.findByRole("button", { name: goOnThere }));
		fireEvent.click(await screen.findByRole("button", { name: t("agents.projectAccounts.replaceAndGoOn") }));
		await waitFor(() => expect(calls.move).toHaveBeenCalledTimes(3));
		expect(calls.error).not.toHaveBeenCalled();
	});

	it("says that the folder's question is waiting, not that the move failed", async () => {
		calls.move.mockRejectedValueOnce(new AccountSwitchFailure("account_move_asks_folder", "Codex doesn't trust this folder yet."));
		titleMenu();
		await choose("Codex work");
		await waitFor(() => expect(calls.toast).toHaveBeenCalledWith("Codex doesn't trust this folder yet.", expect.anything()));
		expect(calls.error).not.toHaveBeenCalled();
	});

	it("says why the agent stayed", async () => {
		calls.move.mockRejectedValueOnce(new Error("no room"));
		titleMenu();
		await choose("Codex work");
		await waitFor(() =>
			expect(calls.error).toHaveBeenCalledExactlyOnceWith(
				t("agents.chat.recovery.goOnWithFailed", { provider: "Codex", reason: "no room" }),
			),
		);
	});
});
