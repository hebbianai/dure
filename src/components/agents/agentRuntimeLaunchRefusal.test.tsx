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
import { useAgentPanelState } from "@/components/panels/useAgentPanelState";
import { AT_REST_CAPABILITY } from "@/lib/agents/agentRuntimeAtRest";
import { setLang, t } from "@/lib/i18n";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import {
	agentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { AgentLaunchSelectionControls } from "@/test/agentLaunchSelectionControls";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { codexModelCatalog } from "@/test/providerModelCatalogFixtures";
import { openSelect } from "@/test/select";

const mocks = vi.hoisted(() => ({
	inspect: vi.fn(),
	transition: vi.fn(),
	transitionAtRest: vi.fn(),
	converge: vi.fn(),
	profiles: vi.fn(),
}));

vi.mock("@/lib/ipc/dureAgentRuntime", async (original) => {
	const { inspectChangeOver } = await import("@/test/dureAgentRuntimeFixtures");
	return {
		...(await original<object>()),
		createDureAgentRuntimeClient: () => ({
			inspect: mocks.inspect,
			inspectExact: mocks.inspect,
			inspectChange: inspectChangeOver(mocks.inspect),
			transition: mocks.transition,
			transitionAtRest: mocks.transitionAtRest,
		}),
	};
});
vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...(await original<object>()),
	listDureBackendProfilesIfAny: async () => mocks.profiles(),
}));
vi.mock("@/lib/sessions/managed/managedAgentRehostConvergence", () => ({
	convergeManagedAgentRehost: mocks.converge,
}));

const originalConversation = "conversation-command-n";
const source = {
	state: "stable" as const,
	agentId: "agent-1",
	providerId: "codex" as const,
	backend: { id: "local", generation: "backend-1" },
	backendProfileId: "local",
	routeAuthority: testDureBackendRouteAuthority("local", "backend-1"),
	selectionRevision: 2,
	interactionProfile: "native_cli" as const,
	executionProfile: { kind: "provider_default" as const },
	providerConversationRef: originalConversation,
	sessionId: "session-1",
	workspaceId: "workspace-1",
	launchIdempotencyKey: "create-1",
	stopFence: stopFenceFixture(),
	launchSelection: {
		model: "gpt-6-astra",
		effort: "high",
		permissionMode: "default" as const,
	},
};
/** Whether the agent's backend keeps a change for the agent's rest. One that
 * keeps none gets the request it always got, and refuses a busy agent's. */
const backendKeeps = (keeps: boolean) =>
	mocks.profiles.mockReturnValue([
		{
			id: "local",
			protocolSupported: true,
			missingCapabilities: keeps ? [] : [AT_REST_CAPABILITY],
		},
	]);
beforeEach(() => {
	setLang("en");
	vi.resetAllMocks();
	backendKeeps(false);
	mocks.converge.mockResolvedValue(null);
	mocks.inspect.mockResolvedValue(source);

	useStore.setState({
		agents: [
			agentFixture({
				conversationId: originalConversation,
				runtimeBinding: managedBindingFixture({
					backendProfileId: "local",
					stopFence: source.stopFence,
				}),
			}),
		],
		projects: [
			{
				id: "project-1",
				name: "Project",
				path: "/repo",
				kind: "local",
				isRepo: true,
			},
		],
		agentRuntimeLaunchPresentation: {},
		sessionAgentRuntimeState: {},
	});
});

/** The pane's launch pills. With `pendingHolds`, a waiting change keeps
 * the pane busy, as it keeps an Agent's terminal pane. */
function PaneControls({ pendingHolds = false }: { pendingHolds?: boolean }) {
	const { launchSelection } = useAgentPanelState("agent-1", "agent:agent-1");
	const pending = useStore((state) => Boolean(state.agents[0]?.atRest));
	return (
		<AgentLaunchSelectionControls
			runtime="chat"
			provider="codex"
			catalog={[
				...codexModelCatalog,
				{
					...codexModelCatalog[0],
					value: "gpt-6-astra",
					displayName: "GPT-6 Astra",
				},
			]}
			launch={launchSelection}
			observedModel="gpt-6-astra"
			busy={pendingHolds && pending}
		/>
	);
}
function working() {
	useStore.setState({
		sessionAgentRuntimeState: {
			"session-1": {
				terminalEpoch: source.stopFence.terminalEpoch,
				revision: "2",
				observedThroughOutputSeq: "5",
				lifecycle: "running",
				activity: "working",
				attention: "none",
				source: "provider_event",
				turnCompletedCount: "0",
			},
		},
	});
}
const refusal = (code: string, reasonCode?: string) =>
	new DureAgentRuntimeSourceActiveError(
		new DureBackendRequestError(
			code,
			code,
			{ kind: "operation", disposition: "terminal" },
			reasonCode === undefined ? undefined : { reasonCode },
		),
		2,
	);
/** The model a working agent's backend keeps for the agent's rest. */
const KEPT = {
	changeId: "change-1",
	askedRevision: 2,
	choice: { model: { id: "gpt-5.6-sol" } },
	askedAtMs: 1_000,
	deadlineMs: 2_000,
};
const sol = { model: "gpt-5.6-sol", effort: "high", permissionMode: "default" };
/** A model pick that the backend of a working agent keeps for the agent's
 * rest, on a pane the waiting change keeps busy. Returns how to open the
 * clock's menu. */
async function pendModelPick() {
	backendKeeps(true);
	working();
	mocks.transitionAtRest.mockResolvedValueOnce({ kind: "waits", atRest: KEPT });
	render(<PaneControls pendingHolds />);
	openSelect(
		screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }),
	);
	fireEvent.click(screen.getByRole("option", { name: "GPT-5.6 Sol" }));
	const pendingButton = await screen.findByRole("button", {
		name: t("agents.runtime.settingsPending"),
	});
	expect(useStore.getState().agents[0].atRest).toEqual(KEPT);
	// From here on its backend shows what it keeps.
	mocks.inspect.mockResolvedValue({ ...source, atRest: KEPT });
	return () =>
		fireEvent.pointerDown(pendingButton, {
			button: 0,
			ctrlKey: false,
			pointerType: "mouse",
		});
}

const edits = [
	{ name: "model", trigger: "agents.chat.modelLabel", choice: "GPT-5.6 Sol" },
	{ name: "effort", trigger: "agents.chat.effortLabel", choice: "XHigh" },
	{
		name: "permission",
		trigger: "agents.chat.permissionLabel",
		choice: "Bypass approvals",
	},
] as const;
afterEach(cleanup);
describe("runtime setting refusal through the mounted controls", () => {
	// Only a model, an effort and an account can wait: an agent must not be
	// able to leave itself a wider permission for its next rest (#3902).
	it.each([
		{
			// Nothing waits, so it says to pick again once the turn ends.
			code: "agent_runtime_source_busy",
			reason: "agent_working",
			words: "agents.runtime.permissionsBusyRefused",
		},
		{
			// No turn runs: the person's own unsent text is in the way.
			code: "agent_runtime_source_busy",
			reason: "controller_input_pending",
			words: "agents.runtime.sourceActive",
		},
		{
			code: "agent_runtime_source_retained",
			reason: undefined,
			words: "agents.runtime.sourceRetained",
		},
	] as const)(
		"says that a busy agent's permission edit is refused ($code, $reason), and keeps nothing waiting",
		async ({ code, reason, words }) => {
			backendKeeps(true);
			working();
			mocks.transitionAtRest.mockRejectedValue(refusal(code, reason));
			render(<PaneControls />);
			openSelect(
				screen.getByRole("combobox", {
					name: t("agents.chat.permissionLabel"),
				}),
			);
			fireEvent.click(screen.getByRole("option", { name: "Bypass approvals" }));
			await waitFor(() =>
				expect(screen.getByRole("alert").textContent).toBe(t(words)),
			);
			expect(mocks.transitionAtRest).toHaveBeenCalledExactlyOnceWith(
				expect.objectContaining({
					sourceStopPolicy: "preserve",
					expectedSourceRevision: 2,
					targetLaunchSelection: {
						model: "gpt-6-astra",
						effort: "high",
						permissionMode: "skip_permissions",
					},
					atRest: {},
				}),
			);
			expect(mocks.transition).not.toHaveBeenCalled();
			const agent = useStore.getState().agents[0];
			expect(agent.atRest).toBeUndefined();
			expect(agent.pendingCredentialSwitch).toBeUndefined();
			expect(agent.sessionId).toBe("session-1");
			expect(
				screen.queryByRole("button", {
					name: t("agents.runtime.settingsPending"),
				}),
			).toBeNull();
		},
	);

	it("can cancel a waiting settings change from the pending menu of a pane it keeps busy (#2718)", async () => {
		const openPendingMenu = await pendModelPick();
		// The agent already runs on what is left, so its backend keeps nothing.
		mocks.transitionAtRest.mockResolvedValueOnce({
			kind: "applied",
			result: source,
		});
		openPendingMenu();
		fireEvent.click(
			await screen.findByRole("menuitem", {
				name: t("agents.runtime.cancelPendingSettings"),
			}),
		);
		await waitFor(() =>
			expect(useStore.getState().agents[0].atRest).toBeUndefined(),
		);
		expect(mocks.transitionAtRest).toHaveBeenCalledTimes(2);
		const removal = mocks.transitionAtRest.mock.calls[1][0];
		expect(removal).toMatchObject({
			sourceStopPolicy: "preserve",
			expectedSourceRevision: 2,
			atRest: { replaces: KEPT.changeId },
		});
		expect(removal.targetLaunchSelection).toBeUndefined();
		expect(mocks.transition).not.toHaveBeenCalled();
		expect(useStore.getState().agents[0].sessionId).toBe("session-1");
		expect(useStore.getState().agents[0].conversationId).toBe(
			originalConversation,
		);
	});

	it("can apply a waiting settings change from the pending menu of a pane it keeps busy (#2718)", async () => {
		const openPendingMenu = await pendModelPick();
		mocks.transition
			.mockRejectedValueOnce(refusal("agent_runtime_source_busy"))
			.mockImplementationOnce(async (request) => ({
				...source,
				selectionRevision: 3,
				sessionId: "session-next",
				launchSelection: request.targetLaunchSelection,
			}));
		openPendingMenu();
		await screen.findByText(t("agents.runtime.discardSourceDescription"));
		fireEvent.click(
			await screen.findByRole("menuitem", {
				name: t("agents.runtime.applySettingsNow"),
			}),
		);
		await waitFor(() =>
			expect(useStore.getState().agents[0].sessionId).toBe("session-next"),
		);
		expect(useStore.getState().agents[0].atRest).toBeUndefined();
		// An agent that came to rest takes it without a stop; a busy one is
		// stopped at the revision its refusal named.
		expect(
			mocks.transition.mock.calls.map(([request]) => request.sourceStopPolicy),
		).toEqual(["preserve", "discard"]);
		expect(mocks.transition).toHaveBeenLastCalledWith(
			expect.objectContaining({
				expectedSourceRevision: 2,
				targetLaunchSelection: sol,
			}),
		);
		expect(mocks.transitionAtRest).toHaveBeenCalledOnce();
		expect(useStore.getState().agents[0].conversationId).toBe(
			originalConversation,
		);
	});

	// A change that ended no longer waits: "Interrupt and apply now" on it
	// interrupts and applies, and starts no other wait (#3902).
	it("interrupts a working agent to apply a change that ended, and keeps nothing waiting", async () => {
		const openPendingMenu = await pendModelPick();
		const ended = { ...KEPT, cause: "deadline_passed" };
		mocks.inspect.mockResolvedValue({ ...source, atRest: ended });
		act(() =>
			useStore.setState((state) => ({
				agents: state.agents.map((agent) => ({ ...agent, atRest: ended })),
			})),
		);
		await screen.findByRole("button", {
			name: t("agents.runtime.pendingSettingsFailed", {
				error: t("agents.runtime.waitRanOut"),
			}),
		});
		mocks.transition
			.mockRejectedValueOnce(refusal("agent_runtime_source_busy"))
			.mockImplementationOnce(async (request) => ({
				...source,
				selectionRevision: 3,
				sessionId: "session-next",
				launchSelection: request.targetLaunchSelection,
			}));
		openPendingMenu();
		// Nothing is pending any more: the second act keeps what the agent has.
		expect(
			await screen.findByRole("menuitem", {
				name: t("agents.runtime.keepCurrentSettings"),
			}),
		).toBeTruthy();
		expect(
			screen.queryByRole("menuitem", {
				name: t("agents.runtime.cancelPendingSettings"),
			}),
		).toBeNull();
		fireEvent.click(
			screen.getByRole("menuitem", {
				name: t("agents.runtime.applySettingsNow"),
			}),
		);
		await waitFor(() =>
			expect(useStore.getState().agents[0].sessionId).toBe("session-next"),
		);
		expect(
			mocks.transition.mock.calls.map(([request]) => [
				request.sourceStopPolicy,
				request.targetLaunchSelection,
			]),
		).toEqual([
			["preserve", sol],
			["discard", sol],
		]);
		// Only the pick itself ever asked to wait.
		expect(mocks.transitionAtRest).toHaveBeenCalledOnce();
		expect(useStore.getState().agents[0].atRest).toBeUndefined();
	});

	it("applies a waiting change once: Cancel that comes while it applies asks its backend for nothing (#2718)", async () => {
		const openPendingMenu = await pendModelPick();
		let finish!: () => void;
		mocks.transition
			.mockRejectedValueOnce(refusal("agent_runtime_source_busy"))
			.mockImplementationOnce(
				(request) =>
					new Promise((resolve) => {
						finish = () =>
							resolve({
								...source,
								selectionRevision: 3,
								sessionId: "session-next",
								launchSelection: request.targetLaunchSelection,
							});
					}),
			);
		openPendingMenu();
		fireEvent.click(
			await screen.findByRole("menuitem", {
				name: t("agents.runtime.applySettingsNow"),
			}),
		);
		await waitFor(() => expect(mocks.transition).toHaveBeenCalledTimes(2));
		expect(mocks.transition).toHaveBeenLastCalledWith(
			expect.objectContaining({
				sourceStopPolicy: "discard",
				expectedSourceRevision: 2,
			}),
		);

		// While it applies the person cancels: that takes nothing back and
		// asks for nothing.
		openPendingMenu();
		fireEvent.click(
			await screen.findByRole("menuitem", {
				name: t("agents.runtime.cancelPendingSettings"),
			}),
		);
		await act(async () => {});
		expect(mocks.transitionAtRest).toHaveBeenCalledOnce();
		expect(useStore.getState().agents[0].atRest).toEqual(KEPT);

		await act(async () => finish());
		await waitFor(() =>
			expect(useStore.getState().agents[0].sessionId).toBe("session-next"),
		);
		expect(useStore.getState().agents[0].atRest).toBeUndefined();
		expect(mocks.transition).toHaveBeenCalledTimes(2);
		expect(mocks.transitionAtRest).toHaveBeenCalledOnce();
	});

	it.each(edits)(
		"$name explains a retained source without a generic runtime failure",
		async ({ trigger, choice }) => {
			mocks.transition.mockRejectedValue(
				new DureAgentRuntimeSourceActiveError(
					new DureBackendRequestError(
						"agent_runtime_source_retained",
						"agent_runtime_source_retained",
						{ kind: "operation", disposition: "terminal" },
					),
					2,
				),
			);
			render(<PaneControls />);
			openSelect(screen.getByRole("combobox", { name: t(trigger) }));
			fireEvent.click(screen.getByRole("option", { name: choice }));
			await waitFor(() => expect(mocks.transition).toHaveBeenCalledOnce());
			await waitFor(() =>
				expect(screen.getByRole("alert").textContent).toBe(
					"Settings unchanged. The current session could not be safely paused.",
				),
			);
			expect(screen.queryByText(t("agents.runtime.pickFailed"))).toBeNull();
			expect(mocks.transition).toHaveBeenCalledWith(
				expect.objectContaining({ sourceStopPolicy: "preserve" }),
			);
			expect(useStore.getState().agents[0].conversationId).toBe(
				originalConversation,
			);
			expect(useStore.getState().agents[0].sessionId).toBe(source.sessionId);
			mocks.transition.mockImplementationOnce(async (request) => ({
				...source,
				selectionRevision: 3,
				sessionId: "session-next",
				launchSelection: request.targetLaunchSelection,
			}));
			openSelect(screen.getByRole("combobox", { name: t(trigger) }));
			fireEvent.click(screen.getByRole("option", { name: choice }));
			await waitFor(() =>
				expect(useStore.getState().agents[0].sessionId).toBe("session-next"),
			);
			expect(screen.queryByRole("alert")).toBeNull();
			expect(mocks.transition).toHaveBeenCalledTimes(2);
			expect(
				mocks.transition.mock.calls.every(
					([request]) => request.sourceStopPolicy === "preserve",
				),
			).toBe(true);
			expect(useStore.getState().agents[0].conversationId).toBe(
				originalConversation,
			);
		},
	);
	it.each(["active", "unknown"] as const)(
		"keeps %s failures distinct",
		async (kind) => {
			mocks.transition.mockRejectedValue(
				kind === "active"
					? new DureAgentRuntimeSourceActiveError(
							new DureBackendRequestError("agent_runtime_source_busy", "busy", {
								kind: "operation",
								disposition: "terminal",
							}),
							2,
						)
					: new Error("backend_transport_closed"),
			);
			render(<PaneControls />);
			openSelect(
				screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }),
			);
			fireEvent.click(screen.getByRole("option", { name: "GPT-5.6 Sol" }));
			await waitFor(() =>
				expect(screen.getByRole("alert").textContent).toBe(
					t(
						kind === "active"
							? "agents.runtime.sourceActive"
							: "agents.runtime.pickFailed",
					),
				),
			);
			expect(mocks.transition).toHaveBeenCalledOnce();
			expect(useStore.getState().agents[0].sessionId).toBe(source.sessionId);
		},
	);
});
