// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	NativeAgentToolbar,
	type NativeAgentToolbarRuntime,
} from "@/components/panels/NativeAgentToolbar";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import { hmuxManagedBinding } from "@/lib/terminal/terminalBinding";
import {
	AGENT_TOOLBAR_CONTROLS,
	type AgentToolbarControlId,
	type AgentToolbarSurface,
	agentToolbarControlOffered,
} from "@/lib/workspace/pane/agentToolbarControls";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import {
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { focusByKeyboard } from "@/test/keyboardFocus";

vi.mock("@/components/scm/useGitAvailability", () => ({
	useGitAvailability: () => ({ state: { status: "available" } }),
}));

/** The remote backend's registry; every other read goes as it would. */
const registry = vi.hoisted(() => ({ get: vi.fn() }));
vi.mock("@/lib/ipc/dureAccountRecovery", async (importOriginal) => {
	const real =
		await importOriginal<typeof import("@/lib/ipc/dureAccountRecovery")>();
	return {
		...real,
		createAccountRecoveryClient: (
			...args: Parameters<typeof real.createAccountRecoveryClient>
		) => ({
			...real.createAccountRecoveryClient(...args),
			...(args[0] === "build-box" ? { get: registry.get } : {}),
		}),
	};
});

const signIn = vi.hoisted(() => ({ run: vi.fn() }));
vi.mock("@/lib/agents/backendSignIn", async (original) => ({
	...(await original<typeof import("@/lib/agents/backendSignIn")>()),
	runBackendSignIn: signIn.run,
}));

const agent = managedAgentFixture({ runtimeBinding: hmuxManagedBinding("session-1", "workspace-1") });
const binding = hmuxManagedBinding("session-1", "workspace-1");

function launchSelection(): AgentLaunchSelectionSurface {
	return {
		presentation: {
			loaded: true,
			hydrationError: false,
			model: "gpt-fixture",
			effort: "high",
			permissionMode: "default",
			switching: false,
			error: null,
			observedModel: null,
			catalog: { offered: true, status: "idle" },
			modelOptions: [{ value: "gpt-fixture", label: "GPT Fixture" }],
			effortOptions: [{ value: "high", label: "High" }],
			permissionOptions: [{ value: "default", label: "Default" }],
		},
		run: vi.fn(async () => {}),
	};
}

/** Everything a pane supplies, so only the surface rule can remove a control. */
function completeRuntime(surface: AgentToolbarSurface): NativeAgentToolbarRuntime {
	return {
		surface,
		transitioning: false,
		setTransitioning: vi.fn(),
		conversationViewDisabled: false,
		presentFork: vi.fn(),
		account: {
			switch: vi.fn(async () => {}),
			applyPending: vi.fn(async () => {}),
			cancelPending: vi.fn(async () => {}),
		},
		view: {
			setView: vi.fn(async () => {}),
			requestChat: vi.fn(async () => "completed" as const),
			applyChatNow: vi.fn(async () => {}),
			cancelChat: vi.fn(async () => {}),
		},
		projectMove: { prepare: vi.fn() },
		launchSelection: launchSelection(),
		history: {
			actionLease: {
				busy: false,
				run: async (_target: unknown, action: () => Promise<void>) => {
					await action();
					return true;
				},
			},
			activeConversationId: null,
			activity: "waiting",
			conversations: [],
			mutationAllowed: true,
			mutationDisabledTitle: "",
			onError: vi.fn(),
			onLoad: vi.fn(),
			onSwitchExisting: vi.fn(async () => {}),
			paneDesktopId: "desktop-1",
			panelId: "agent:agent-1",
			projectKind: "local",
			resuming: false,
		},
	};
}

function renderedControls(
	runtime: NativeAgentToolbarRuntime,
	shown = agent,
	shownBinding = binding,
) {
	render(<NativeAgentToolbar agent={shown} binding={shownBinding} runtime={runtime} />);
	// The shared launch trigger opens the same toolbar slots in a portal.
	const trigger = screen.queryByRole("button", { name: t("work.new.runSettings") });
	if (trigger) fireEvent.keyDown(trigger, { key: "Enter" });
	const ids = [...document.querySelectorAll("[data-agent-toolbar-control]")]
		.map((node) => node.getAttribute("data-agent-toolbar-control"))
		.sort();
	cleanup();
	return ids;
}

function offeredOn(surface: AgentToolbarSurface): AgentToolbarControlId[] {
	return AGENT_TOOLBAR_CONTROLS.map((control) => control.id)
		.filter((id) => agentToolbarControlOffered(id, surface))
		.sort();
}

beforeEach(() => {
	useStore.setState((state) => ({
		uiPrefs: {
			...state.uiPrefs,
			hiddenToolbarControls: [],
		},
		agents: [agent],
		projects: [
			{
				id: agent.projectId,
				name: "Project",
				path: "/repo",
				kind: "local",
				isRepo: true,
			},
		],
		accounts: [
			{ id: "account-1", provider: "codex", name: "Work", dir: "/a/work" },
		],
		sessionAgentRuntimeState: {},
	}));
});

afterEach(cleanup);

describe("NativeAgentToolbar surfaces", () => {
	it("leaves project move to the pane menu", () => {
		expect(renderedControls(completeRuntime("pane"))).toEqual(
			offeredOn("pane"),
		);
		expect(offeredOn("pane")).toEqual(
			AGENT_TOOLBAR_CONTROLS.map((control) => control.id).filter(id => id !== "project-move").sort(),
		);
	});

	it("drops a control from the large window only by the catalog's rule", () => {
		// The same complete runtime: a control can leave the large window only
		// through its `largeWindow` rule, never through what a surface supplies.
		expect(renderedControls(completeRuntime("large_window"))).toEqual(
			offeredOn("large_window"),
		);
	});

	it("offers the account switch in the large window while its source pane is known", async () => {
		const { container } = render(
			<NativeAgentToolbar
				agent={agent}
				binding={binding}
				runtime={completeRuntime("large_window")}
			/>,
		);
		fireEvent.pointerDown(
			container.querySelector(
				'[data-agent-toolbar-control="account"] button',
			) as HTMLButtonElement,
			{ button: 0 },
		);
		const item = (await screen.findByText("Work")).closest(
			'[role="menuitemradio"], [role="menuitem"]',
		);
		expect(item?.getAttribute("aria-disabled")).not.toBe("true");
	});

	it("names the account of a login that goes by its folder's name, and marks it in the menu (#3901)", async () => {
		// A login registered from the CLI is recorded under its folder's name;
		// the app's account for that folder has its own ID.
		const onFolder = {
			...agent,
			executionProfile: {
				kind: "credential_reference" as const,
				reference_id: "codex-work",
				credential_generation: null,
			},
		};
		useStore.setState({
			agents: [onFolder],
			accounts: [
				{ id: "account-1", provider: "codex", name: "Work", dir: "/a/codex-work" },
			],
		});
		const { container } = render(
			<NativeAgentToolbar
				agent={onFolder}
				binding={binding}
				runtime={completeRuntime("large_window")}
			/>,
		);
		const control = container.querySelector(
			'[data-agent-toolbar-control="account"] button',
		) as HTMLButtonElement;
		expect(control.textContent).toContain("Work");
		expect(control.textContent).not.toContain(t("common.default"));
		fireEvent.pointerDown(control, { button: 0 });
		await screen.findByRole("menu");
		// The menu's check is on that account, and on no other row: before, it
		// was on none, and the control read "Default".
		const checked = screen
			.getAllByRole("menuitem")
			.filter((item) => item.querySelector("svg.text-status-run"));
		expect(checked.map((item) => item.textContent)).toEqual([
			expect.stringContaining("Work"),
		]);
	});

	it("names a login no account here lists by its registration, never as Default, and checks no row (#3901)", async () => {
		const unlisted = {
			...agent,
			executionProfile: {
				kind: "credential_reference" as const,
				reference_id: "codex-team",
				credential_generation: null,
			},
		};
		useStore.setState({ agents: [unlisted] });
		const { container } = render(
			<NativeAgentToolbar
				agent={unlisted}
				binding={binding}
				runtime={completeRuntime("large_window")}
			/>,
		);
		const control = container.querySelector(
			'[data-agent-toolbar-control="account"] button',
		) as HTMLButtonElement;
		expect(control.textContent).toContain("team");
		expect(control.textContent).not.toContain(t("common.default"));
		fireEvent.pointerDown(control, { button: 0 });
		await screen.findByRole("menu");
		// Unknown is not the default: no row is the one in use, so every pick
		// is a real switch.
		expect(
			screen
				.getAllByRole("menuitem")
				.filter((item) => item.querySelector("svg.text-status-run")),
		).toEqual([]);
	});

	it("disables every source-pane control while the source pane is unknown", async () => {
		const { container } = render(
			<NativeAgentToolbar
				agent={agent}
				binding={binding}
				runtime={{
					...completeRuntime("large_window"),
					sourceUnavailableTitle: "source pane missing",
				}}
			/>,
		);
		const view = container.querySelector(
			'[data-agent-toolbar-control="view-switch"] button',
		) as HTMLButtonElement | null;
		expect(view?.disabled).toBe(true);
		const projectMove = container.querySelector(
			'[data-agent-toolbar-control="project-move"] button',
		) as HTMLButtonElement;
		expect(projectMove.getAttribute("aria-disabled")).toBe("true");
		focusByKeyboard(projectMove);
		expect(screen.getByRole("tooltip").textContent).toBe("source pane missing");
		// The account menu still opens for account management; only the
		// switch itself, which runs in the source pane, is unavailable.
		const account = container.querySelector(
			'[data-agent-toolbar-control="account"] button',
		) as HTMLButtonElement;
		fireEvent.pointerDown(account, { button: 0 });
		const item = (await screen.findByText("Work")).closest(
			'[role="menuitemradio"], [role="menuitem"]',
		);
		expect(item?.getAttribute("aria-disabled")).toBe("true");
	});
});

describe("NativeAgentToolbar beside the Conversation (#2718)", () => {
	const conversationBinding = managedBindingFixture({
		sessionId: "session-1",
		workspaceId: "workspace-1",
		conversationIdentity: {
			...stopFenceFixture({ terminalEpoch: "epoch-1" }),
			schemaVersion: 1,
			sessionId: "session-1",
			workspaceId: "workspace-1",
			revision: "1",
			observedThroughOutputSeq: "1",
			source: "provider_event",
			providerId: "codex",
			conversationId: "conversation-1",
		},
	});
	const launchControls = (nativeView: "terminal" | "conversation") => {
		const shown = managedAgentFixture({
			provider: "codex",
			runtimeBinding: conversationBinding,
			nativeView,
		});
		return renderedControls(completeRuntime("pane"), shown, conversationBinding)
			.filter((id) => id?.startsWith("launch-"));
	};

	beforeEach(() => {
		useStore.setState({
			sessionAgentRuntimeState: {
				[agent.sessionId]: {
					terminalEpoch: "epoch-1",
					revision: "1",
					observedThroughOutputSeq: "1",
					source: "provider_event",
					lifecycle: "running",
					activity: "waiting",
					attention: "none",
				},
			},
		});
	});

	it("leaves the launch menu to the composer while the Conversation is shown", () => {
		expect(launchControls("terminal")).toEqual([
			"launch-effort",
			"launch-model",
			"launch-permissions",
		]);
		expect(launchControls("conversation")).toEqual([]);
	});

	it("keeps the launch menu while the Conversation cannot be shown, which shows the terminal", () => {
		useStore.setState({ sessionAgentRuntimeState: {} });
		expect(launchControls("conversation")).toEqual([
			"launch-effort",
			"launch-model",
			"launch-permissions",
		]);
	});
});

describe("NativeAgentToolbar on a remote backend (#1432)", () => {
	const registered = (referenceId: string, credentialGeneration: string) => ({
		schemaVersion: 1 as const,
		providerId: "codex",
		referenceId,
		credentialGeneration,
	});
	const remoteBinding = {
		schemaVersion: 1 as const,
		runtime: "hmux_managed_v1" as const,
		source: "ssh" as const,
		hostId: "host-1",
		sessionId: "session-remote",
		workspaceId: "workspace-remote",
		createIdempotencyKey: "create-remote",
		commandBridgeNonce: "nonce-remote",
		backendProfileId: "build-box",
	};
	const remoteAgent = managedAgentFixture({
		id: "agent-remote",
		projectId: "project-remote",
		runtimeBinding: remoteBinding,
		executionProfile: {
			kind: "credential_reference",
			reference_id: "codex-work",
			credential_generation: "generation-work",
		},
	});

	beforeEach(() => {
		registry.get.mockReset();
		registry.get.mockResolvedValue({
			profiles: [
				registered("codex-work", "generation-work"),
				registered("codex-home", "generation-home"),
			],
			policy: null,
			logins: new Map([
				["generation-home", { signedIn: false, usage: null }],
			]),
		});
		useStore.setState((state) => ({
			agents: [...state.agents, remoteAgent],
			projects: [
				...state.projects,
				{
					id: "project-remote",
					name: "Remote",
					path: "/srv/repo",
					kind: "ssh",
					sshHostId: "host-1",
					isRepo: true,
				},
			],
		}));
	});

	it("offers the logins that backend registered, observed as the menu opens, and switches to one", async () => {
		const runtime = completeRuntime("pane");
		const { container } = render(
			<NativeAgentToolbar
				agent={remoteAgent}
				binding={remoteBinding}
				runtime={runtime}
			/>,
		);
		const trigger = container.querySelector(
			'[data-agent-toolbar-control="account"] button',
		) as HTMLButtonElement;
		// The trigger names the agent's login on that host, never this
		// computer's account or the default.
		await vi.waitFor(() => expect(trigger.textContent).toBe("work"));
		expect(registry.get).toHaveBeenLastCalledWith("codex", undefined, {
			observeLogins: false,
		});

		fireEvent.pointerDown(trigger, { button: 0 });
		const home = (await screen.findByText("home")).closest(
			'[role="menuitem"]',
		) as HTMLElement;
		expect(registry.get).toHaveBeenLastCalledWith("codex", undefined, {
			observeLogins: true,
		});
		expect(home.textContent).toContain(t("agents.status.signedOut"));
		// This computer's account and the action that copies one to the host
		// are not offered: the backend's logins stay on its host, where an
		// account is added or signed in again (#2298).
		expect(screen.queryByText("Work")).toBeNull();
		expect(screen.getByText(t("agents.account.add"))).toBeTruthy();
		expect(screen.queryByText(t("agents.account.copyLocalToHost"))).toBeNull();

		fireEvent.click(home);
		await vi.waitFor(() =>
			expect(runtime.account.switch).toHaveBeenCalledWith("codex-home"),
		);
	});

	it("signs a signed-out login in again on that backend, until its dialog closes (#2298)", async () => {
		const cancel = vi.fn();
		signIn.run.mockReturnValue({ answer: vi.fn(), cancel });
		const { container } = render(
			<NativeAgentToolbar
				agent={remoteAgent}
				binding={remoteBinding}
				runtime={completeRuntime("pane")}
			/>,
		);
		const trigger = container.querySelector(
			'[data-agent-toolbar-control="account"] button',
		) as HTMLButtonElement;
		await vi.waitFor(() => expect(trigger.textContent).toBe("work"));
		fireEvent.pointerDown(trigger, { button: 0 });
		fireEvent.click(
			await screen.findByRole("menuitem", {
				name: t("agents.chat.recovery.signInTo", { account: "home" }),
			}),
		);
		await screen.findByRole("dialog");
		expect(signIn.run.mock.calls[0][0]).toEqual({
			profileId: "build-box",
			provider: "codex",
			directory: "codex-home",
			again: true,
		});
		expect(cancel).not.toHaveBeenCalled();
		fireEvent.click(screen.getByRole("button", { name: t("common.cancel") }));
		await vi.waitFor(() => expect(cancel).toHaveBeenCalledOnce());
		expect(screen.queryByRole("dialog")).toBeNull();
	});
});

describe("NativeAgentToolbar on an SSH Host without a backend", () => {
	const sshBinding = {
		schemaVersion: 1 as const,
		runtime: "hmux_managed_v1" as const,
		source: "ssh" as const,
		hostId: "host-1",
		sessionId: "session-ssh",
		workspaceId: "workspace-ssh",
		createIdempotencyKey: "create-ssh",
		commandBridgeNonce: "nonce-ssh",
	};
	const sshAgent = managedAgentFixture({
		id: "agent-ssh",
		projectId: "project-ssh",
		runtimeBinding: sshBinding,
		executionProfile: {
			kind: "credential_reference",
			reference_id: "account-1",
			credential_generation: "generation-1",
		},
	});

	beforeEach(() => {
		useStore.setState((state) => ({
			agents: [...state.agents, sshAgent],
			projects: [
				...state.projects,
				{
					id: "project-ssh",
					name: "Host project",
					path: "/srv/repo",
					kind: "ssh",
					sshHostId: "host-1",
					isRepo: true,
				},
			],
			accounts: [
				{ id: "account-1", provider: "codex", name: "Work", dir: "/a/work" },
				{ id: "account-2", provider: "codex", name: "Spare", dir: "/a/spare" },
			],
		}));
	});

	it("offers to sign in on the Host for the account a failed switch was moving to", async () => {
		const openLogin = vi.fn();
		const pane = completeRuntime("pane");
		const runtime = {
			...pane,
			account: {
				...pane.account,
				switch: vi.fn(async () => {
					throw new Error("remote_credential_unavailable");
				}),
				remote: {
					hostName: "Host",
					busy: false,
					openLogin,
					copyToHost: vi.fn(),
				},
			},
		};
		const { container } = render(
			<NativeAgentToolbar agent={sshAgent} binding={sshBinding} runtime={runtime} />,
		);
		const trigger = () =>
			container.querySelector(
				'[data-agent-toolbar-control="account"] button',
			) as HTMLButtonElement;
		fireEvent.pointerDown(trigger(), { button: 0 });
		fireEvent.click(await screen.findByRole("menuitem", { name: /Spare/ }));
		await vi.waitFor(() => expect(runtime.account.switch).toHaveBeenCalled());
		await vi.waitFor(() =>
			expect(trigger().getAttribute("data-credential-state")).toBe("error"),
		);
		fireEvent.pointerDown(trigger(), { button: 0 });
		fireEvent.click(
			await screen.findByRole("menuitem", {
				name: t("agents.account.loginOnHost"),
			}),
		);
		expect(openLogin).toHaveBeenCalledWith(
			expect.objectContaining({ id: "account-2" }),
		);
	});
});
