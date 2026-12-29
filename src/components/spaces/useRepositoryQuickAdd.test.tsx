// @vitest-environment jsdom

import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	ensureProjectForPath: vi.fn(),
	message: vi.fn(),
	showErrorToast: vi.fn(),
	prepare: vi.fn(),
	supports: vi.fn(),
	runPrepared: vi.fn(),
	addAgent: vi.fn(),
	ensureRuntime: vi.fn(),
	ensureDefaults: vi.fn(),
	openAgentPanel: vi.fn(),
	leaveStartRefusalOnPane: vi.fn(),
	openTerminalOnDesktop: vi.fn(),
	withDesktopDockview: vi.fn(),
	readSshHosts: vi.fn(),
	readAgentPanePreferences: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({ message: mocks.message }));
vi.mock("@/lib/agents/agentRegistration", () => ({ addAgent: mocks.addAgent }));
vi.mock("@/lib/sessions/launch/managedRuntimeEnsure", () => ({
	beginManagedRuntimeEnsure: mocks.ensureRuntime,
}));
vi.mock("@/lib/sessions/launch/managedAgentFirstStart", () => ({
	leaveStartRefusalOnPane: mocks.leaveStartRefusalOnPane,
}));
vi.mock("@/lib/settings/providerLaunchDefaults", () => ({
	ensureProviderLaunchDefaultsProjection: mocks.ensureDefaults,
}));
vi.mock("@/lib/toast", () => ({ showErrorToast: mocks.showErrorToast }));
vi.mock("@/lib/ssh/sshHostRefusal", async (original) => ({
	...(await original<typeof import("@/lib/ssh/sshHostRefusal")>()),
	sshRefusalOf: async (cause: Error) =>
		cause.message === "refused"
			? { message: "No trusted key.", steps: [{ text: "Run this.", command: "ssh -- db" }] }
			: null,
}));
vi.mock("@/components/spaces/useSpacesPaneState", () => ({
	ensureProjectForPath: mocks.ensureProjectForPath,
	readAccounts: () => [],
	readActiveAccountId: () => undefined,
	readAgents: () => [],
	readSpaceById: () => ({ id: "space-1", name: "Main" }),
	readSshHosts: mocks.readSshHosts,
	readAgentPanePreferences: mocks.readAgentPanePreferences,
}));
vi.mock("@/lib/agents/addAgentCanonicalRun", () => ({
	prepareCanonicalAddAgentRun: mocks.prepare,
	runPreparedCanonicalAddAgentPresenting: mocks.runPrepared,
	shouldRetryCanonicalAddAgentAction: (cause: unknown) =>
		typeof cause === "object" &&
		cause !== null &&
		(cause as { details?: { retry?: string } }).details?.retry ===
			"same_intent",
	supportsCanonicalAddAgentRun: mocks.supports,
}));
vi.mock("@/lib/workspace/dock/terminalOpen", () => ({
	openTerminalOnDesktop: mocks.openTerminalOnDesktop,
}));
vi.mock("@/lib/workspace/dock", () => ({
	withDesktopDockview: mocks.withDesktopDockview,
	openAgentPanel: mocks.openAgentPanel,
}));
vi.mock("@/lib/workspace/window/windowLabel", () => ({
	presentingWindowLabel: () => "main",
}));
vi.mock("@tauri-apps/api/webviewWindow", async (original) => ({
	...(await original<typeof import("@tauri-apps/api/webviewWindow")>()),
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));

import { useRepositoryQuickAdd } from "@/components/spaces/useRepositoryQuickAdd";
import { ServerSignInNeededError } from "@/lib/agents/serverSignIn";
import { t } from "@/lib/i18n";
import { DureAgentRunError } from "@/lib/ipc/dureAgentRun";

const project = {
	id: "project-1",
	name: "Repo",
	path: "/repo",
	kind: "local" as const,
	isRepo: true,
};
const target = { path: "/repo" };

describe("repository quick Add Agent action", () => {
	afterEach(() => vi.unstubAllEnvs());
	it.each([
		["basic", "terminal"],
		["basic", "chat"],
		["pro", "terminal"],
		["pro", "chat"],
	])("passes the %s interface's %s preference to repository creation", async (interfaceMode, defaultAgentPane) => {
		mocks.readAgentPanePreferences.mockReturnValue({ interfaceMode, defaultAgentPane });
		const { result } = renderHook(() => useRepositoryQuickAdd(vi.fn()));
		await act(async () => result.current.onAddRepositoryAgent("space-1", target, "codex"));
		expect(mocks.prepare.mock.calls[0][0].interactionPreference).toBe(defaultAgentPane === "terminal" ? "native_cli" : undefined);
	});
	beforeEach(() => {
		for (const mock of Object.values(mocks)) mock.mockReset();
		mocks.readSshHosts.mockReturnValue([]);
		mocks.supports.mockImplementation((policy) => policy.project.kind === "local");
		// This window shows the Space: what is asked for opens here.
		mocks.withDesktopDockview.mockImplementation((_id: string, action: () => void) =>
			action(),
		);
		mocks.ensureProjectForPath.mockResolvedValue(project);
		mocks.addAgent.mockResolvedValue({
			id: "remote-1",
			runtimeBinding: { runtime: "hmux_managed_v1", source: "ssh" },
		});
		mocks.ensureRuntime.mockReturnValue({
			source: "ssh",
			receipt: Promise.resolve({ agent: { id: "remote-1" } }),
		});
		mocks.openAgentPanel.mockReturnValue(true);
		mocks.ensureDefaults.mockResolvedValue(undefined);
		mocks.message.mockResolvedValue(undefined);
		// SSH Hosts have no backend unless a test gives one.
		mocks.prepare.mockImplementation(async (policy) =>
			policy.project.kind === "ssh" ? null : { policy },
		);
		mocks.runPrepared.mockResolvedValue({
			run: { agentId: "agent-1" },
			disposition: "pane",
		});
	});

	it("creates an SSH agent in the selected repository without opening options", async () => {
		mocks.ensureProjectForPath.mockResolvedValue({
			...project,
			kind: "ssh",
			sshHostId: "host-1",
		});
		const openDialog = vi.fn();
		const position = {
			referencePanel: "launcher:reserved",
			direction: "within",
		};
		const { result } = renderHook(() =>
			useRepositoryQuickAdd(openDialog, position),
		);
		await act(() =>
			result.current.onAddRepositoryAgent(
				"space-1",
				{ ...target, hostId: "host-1" },
				"codex",
			),
		);
		expect(mocks.addAgent).toHaveBeenCalledWith(
			expect.objectContaining({
				projectId: "project-1",
				provider: "codex",
				accountId: null,
				useWorktree: false,
			}),
		);
		expect(mocks.openAgentPanel).toHaveBeenCalledWith(
			"space-1",
			expect.objectContaining({ id: "remote-1" }),
			position,
		);
		// A Space that is in its own window opens the same agent's pane there.
		expect(mocks.withDesktopDockview).toHaveBeenCalledExactlyOnceWith(
			"space-1",
			expect.any(Function),
			{ kind: "open-agent", agentId: "remote-1" },
		);
		expect(mocks.ensureRuntime).toHaveBeenCalledOnce();
		expect(openDialog).not.toHaveBeenCalled();
		expect(mocks.runPrepared).not.toHaveBeenCalled();
	});

	it("starts an SSH agent through the Host's backend when it has one", async () => {
		mocks.ensureProjectForPath.mockResolvedValue({
			...project,
			kind: "ssh",
			sshHostId: "host-1",
		});
		const prepared = { routeAuthority: { profileId: "build" } };
		mocks.prepare.mockResolvedValue(prepared);
		const { result } = renderHook(() => useRepositoryQuickAdd(vi.fn()));
		await act(() =>
			result.current.onAddRepositoryAgent(
				"space-1",
				{ ...target, hostId: "host-1" },
				"claude",
			),
		);
		expect(mocks.runPrepared).toHaveBeenCalledExactlyOnceWith(
			prepared,
			expect.objectContaining({ spaceId: "space-1" }),
		);
		expect(mocks.addAgent).not.toHaveBeenCalled();
	});

	it("waits for remote creation before presenting the returned Agent", async () => {
		mocks.ensureProjectForPath.mockResolvedValue({
			...project,
			kind: "ssh",
			sshHostId: "host-1",
		});
		const launched = { id: "remote-1", sessionId: "remote-successor" };
		let complete!: (receipt: { agent: typeof launched }) => void;
		const receipt = new Promise<{ agent: typeof launched }>((resolve) => {
			complete = resolve;
		});
		mocks.ensureRuntime.mockReturnValue({ source: "ssh", receipt });
		const { result } = renderHook(() => useRepositoryQuickAdd(vi.fn()));
		const pending = result.current.onAddRepositoryAgent(
			"space-1", target, "codex",
		);
		try {
			await waitFor(() => expect(mocks.ensureRuntime).toHaveBeenCalledOnce());
			expect(mocks.openAgentPanel).not.toHaveBeenCalled();
		} finally {
			await act(async () => {
				complete({ agent: launched });
				await pending;
			});
		}
		expect(mocks.openAgentPanel).toHaveBeenCalledExactlyOnceWith(
			"space-1", launched, undefined,
		);
	});

	it("retries the same SSH registration after a failed create", async () => {
		mocks.ensureProjectForPath.mockResolvedValue({
			...project,
			kind: "ssh",
			sshHostId: "host-1",
		});
		mocks.ensureRuntime.mockImplementationOnce(() => ({
			source: "ssh",
			receipt: Promise.reject(new Error("remote unavailable")),
		}));
		const { result } = renderHook(() => useRepositoryQuickAdd(vi.fn()));
		await act(() =>
			result.current.onAddRepositoryAgent("space-1", target, "codex"),
		);
		expect(mocks.openAgentPanel).not.toHaveBeenCalled();
		await act(() =>
			result.current.onAddRepositoryAgent("space-1", target, "codex"),
		);
		expect(mocks.addAgent).toHaveBeenCalledOnce();
		expect(mocks.ensureRuntime).toHaveBeenCalledTimes(2);
		expect(mocks.ensureRuntime.mock.calls[0]?.[0]).toBe(
			mocks.ensureRuntime.mock.calls[1]?.[0],
		);
		expect(mocks.showErrorToast).toHaveBeenCalledWith(
			expect.stringContaining("remote unavailable"),
			undefined,
		);
	});

	it("opens the agent's pane, which asks, when its account has no sign-in on the server", async () => {
		const refusal = new ServerSignInNeededError("Work", "build-box");
		mocks.ensureProjectForPath.mockResolvedValue({
			...project,
			kind: "ssh",
			sshHostId: "host-1",
		});
		mocks.ensureRuntime.mockImplementationOnce(() => ({
			source: "ssh",
			receipt: Promise.reject(refusal),
		}));
		mocks.openAgentPanel.mockReturnValueOnce("agent:remote-1");
		const position = {
			referencePanel: "launcher:reserved",
			direction: "within" as const,
		};
		const { result } = renderHook(() => useRepositoryQuickAdd(vi.fn(), position));
		await act(() =>
			result.current.onAddRepositoryAgent("space-1", target, "codex"),
		);
		const agent = expect.objectContaining({ id: "remote-1" });
		expect(mocks.openAgentPanel).toHaveBeenCalledExactlyOnceWith("space-1", agent, position);
		expect(mocks.leaveStartRefusalOnPane).toHaveBeenCalledExactlyOnceWith(
			{ desktopId: "space-1", panelId: "agent:remote-1" },
			refusal,
		);
		expect(mocks.showErrorToast).not.toHaveBeenCalled();
		// The agent there is that click's; the next click is a new one.
		await act(() =>
			result.current.onAddRepositoryAgent("space-1", target, "codex"),
		);
		expect(mocks.addAgent).toHaveBeenCalledTimes(2);
	});

	it("coalesces concurrent SSH clicks and creates a new agent after success", async () => {
		mocks.ensureProjectForPath.mockResolvedValue({
			...project,
			kind: "ssh",
			sshHostId: "host-1",
		});
		let complete!: (receipt: { agent: { id: string } }) => void;
		const receipt = new Promise<{ agent: { id: string } }>((resolve) => {
			complete = resolve;
		});
		mocks.ensureRuntime.mockReturnValue({ source: "ssh", receipt });
		const { result } = renderHook(() => useRepositoryQuickAdd(vi.fn()));
		const first = result.current.onAddRepositoryAgent(
			"space-1",
			target,
			"codex",
		);
		const second = result.current.onAddRepositoryAgent(
			"space-1",
			target,
			"codex",
		);
		await act(async () => {
			complete({ agent: { id: "remote-1" } });
			await Promise.all([first, second]);
		});
		expect(mocks.addAgent).toHaveBeenCalledOnce();
		expect(mocks.ensureRuntime).toHaveBeenCalledOnce();
		await act(() =>
			result.current.onAddRepositoryAgent("space-1", target, "codex"),
		);
		expect(mocks.addAgent).toHaveBeenCalledTimes(2);
	});

	it("opens options when the local provider cannot launch directly", async () => {
		mocks.supports.mockReturnValue(false);
		const openDialog = vi.fn();
		const { result } = renderHook(() => useRepositoryQuickAdd(openDialog));
		await act(() =>
			result.current.onAddRepositoryAgent(
				"space-1",
				target,
				"codex",
			),
		);
		expect(openDialog).toHaveBeenCalledWith(
			expect.objectContaining({
				desktopId: "space-1",
				initialPath: "/repo",
				initialProvider: "codex",
			}),
		);
		expect(mocks.addAgent).not.toHaveBeenCalled();
	});

	it("reuses one prepared Run after an unknown outcome, then retires it on success", async () => {
		mocks.runPrepared.mockRejectedValueOnce(
			Object.assign(new Error("outcome unknown"), {
				details: { retry: "same_intent" },
			}),
		);
		const openDialog = vi.fn();
		const { result } = renderHook(() => useRepositoryQuickAdd(openDialog));

		await act(() =>
			result.current.onAddRepositoryAgent("space-1", target, "claude"),
		);
		await act(() =>
			result.current.onAddRepositoryAgent("space-1", target, "claude"),
		);

		expect(mocks.prepare).toHaveBeenCalledOnce();
		expect(mocks.runPrepared).toHaveBeenCalledTimes(2);
		expect(mocks.runPrepared.mock.calls[1]?.[0]).toBe(
			mocks.runPrepared.mock.calls[0]?.[0],
		);

		await act(() =>
			result.current.onAddRepositoryAgent("space-1", target, "claude"),
		);
		expect(mocks.prepare).toHaveBeenCalledTimes(2);
		expect(openDialog).not.toHaveBeenCalled();
	});

	it.each([
		[
			"a failed step",
			new DureAgentRunError("agent_run_stage_failed", "general", {
				stage: "structured_launch",
				errorCode: "a_code",
				providerId: "claude",
			}),
			() => t("agents.startFailure.chatHere", { provider: "Claude Code" }),
		],
		[
			"a start still going on",
			new DureAgentRunError("agent_spawn_applying", t("work.new.startPending"), {}),
			() => t("work.new.startPending"),
		],
	])("says only the sentence for %s", async (_name, cause, sentence) => {
		mocks.runPrepared.mockRejectedValueOnce(cause);
		const { result } = renderHook(() => useRepositoryQuickAdd(vi.fn()));

		await act(() => result.current.onAddRepositoryAgent("space-1", target, "claude"));

		expect(mocks.showErrorToast).toHaveBeenCalledWith(
			sentence(),
			undefined,
		);
	});

	it("retires a terminal failure so the next click is a new action", async () => {
		mocks.runPrepared.mockRejectedValueOnce(new Error("terminal failure"));
		const { result } = renderHook(() => useRepositoryQuickAdd(vi.fn()));

		await act(() =>
			result.current.onAddRepositoryAgent("space-1", target, "claude"),
		);
		await act(() =>
			result.current.onAddRepositoryAgent("space-1", target, "claude"),
		);

		expect(mocks.prepare).toHaveBeenCalledTimes(2);
		expect(mocks.runPrepared.mock.calls[1]?.[0]).not.toBe(
			mocks.runPrepared.mock.calls[0]?.[0],
		);
	});

	it("passes the reserved split slot to canonical presentation without using the active pane", async () => {
		const position = {
			referencePanel: "launcher:reserved",
			direction: "within",
		};
		const { result } = renderHook(() =>
			useRepositoryQuickAdd(vi.fn(), position),
		);
		await act(() =>
			result.current.onAddRepositoryAgent("space-1", target, "claude"),
		);
		expect(mocks.runPrepared).toHaveBeenCalledWith(expect.any(Object), {
			spaceId: "space-1",
			windowLabel: "main",
			position,
		});
	});

	it("says why a Host was refused, with the command", async () => {
		mocks.prepare.mockRejectedValue(new Error("refused"));
		const { result } = renderHook(() => useRepositoryQuickAdd(vi.fn()));
		await act(() =>
			result.current.onAddRepositoryAgent("space-1", target, "claude"),
		);
		expect(mocks.showErrorToast).toHaveBeenCalledWith(
			expect.stringContaining("No trusted key.\nRun this.\nssh -- db"),
			undefined,
		);
	});

	it("reports a failure on the pane it was started from", async () => {
		mocks.prepare.mockRejectedValue(new Error("profile unavailable"));
		const { result } = renderHook(() => useRepositoryQuickAdd(vi.fn(), undefined, "pane-9"));
		await act(() =>
			result.current.onAddRepositoryAgent("space-1", target, "claude"),
		);
		expect(mocks.showErrorToast).toHaveBeenCalledWith(
			expect.stringContaining("profile unavailable"),
			{ paneId: "pane-9" },
		);
	});

	it("starts again from the message when a Host's tools couldn't be downloaded", async () => {
		mocks.prepare.mockRejectedValue(new Error("host_tools_unreachable: x"));
		const { result } = renderHook(() => useRepositoryQuickAdd(vi.fn()));
		await act(() =>
			result.current.onAddRepositoryAgent("space-1", target, "claude"),
		);
		const { action } = mocks.showErrorToast.mock.lastCall?.[1] ?? {};
		const before = mocks.prepare.mock.calls.length;
		await act(async () => action.run());
		await vi.waitFor(() => expect(mocks.prepare.mock.calls.length).toBe(before + 1));
	});

	it("settles a failed launch without waiting for native modal acknowledgement", async () => {
		let acknowledge: (() => void) | undefined;
		mocks.message.mockImplementation(
			() =>
				new Promise<void>((resolve) => {
					acknowledge = resolve;
				}),
		);
		mocks.prepare.mockRejectedValue(new Error("profile unavailable"));
		const { result } = renderHook(() => useRepositoryQuickAdd(vi.fn()));
		let settled = false;
		const action = result.current
			.onAddRepositoryAgent("space-1", target, "claude")
			.then(() => {
				settled = true;
			});
		try {
			await act(async () => {
				await new Promise((resolve) => setTimeout(resolve, 0));
			});
			expect(settled).toBe(true);
			expect(mocks.message).not.toHaveBeenCalled();
			expect(mocks.showErrorToast).toHaveBeenCalledWith(
				expect.stringContaining("profile unavailable"),
				undefined,
			);
			expect(mocks.runPrepared).not.toHaveBeenCalled();
		} finally {
			acknowledge?.();
			await action;
		}
	});
});

describe("repository quick Add Terminal action", () => {
	beforeEach(() => {
		mocks.openTerminalOnDesktop.mockReset();
		mocks.readSshHosts.mockReset().mockReturnValue([{ id: "host-1", name: "build" }]);
	});

	it("opens a terminal in the repository, on the Space it is listed under", () => {
		const { result } = renderHook(() => useRepositoryQuickAdd(vi.fn()));
		act(() => result.current.onAddRepositoryTerminal("space-1", target));
		expect(mocks.openTerminalOnDesktop).toHaveBeenCalledExactlyOnceWith("space-1", {
			kind: "local",
			cwd: "/repo",
		});
	});

	it("opens a remote repository on its own host", () => {
		const { result } = renderHook(() => useRepositoryQuickAdd(vi.fn()));
		act(() =>
			result.current.onAddRepositoryTerminal("space-1", { ...target, hostId: "host-1" }),
		);
		expect(mocks.openTerminalOnDesktop).toHaveBeenCalledExactlyOnceWith("space-1", {
			kind: "ssh",
			hostId: "host-1",
			hostName: "build",
			cwd: "/repo",
		});
	});
});
