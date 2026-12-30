// @vitest-environment jsdom

// What a pane that shows its status card says about an agent that is gone,
// through the real card and the real recovery surface.
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentUpdateRowState } from "@/lib/agents/agentUpdate";
import {
	resetAgentUpdateRunForTest,
	startAgentUpdate,
} from "@/lib/agents/agentUpdateRun";
import { t } from "@/lib/i18n";
import type { HmuxSessionSummary } from "@/lib/ipc";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	beginHmuxPaneRecovery,
	clearHmuxPaneHealth,
	type HmuxPaneRecovery,
} from "@/lib/terminal/hmuxPaneHealthStore";
import type { TerminalAttachRecovery } from "@/lib/terminal/terminalAttachRecovery";
import { hmuxPaneHealthId } from "@/lib/terminal/terminalHealth";
import {
	beginPaneActionProgress,
	registerPaneActions,
} from "@/lib/workspace/pane/paneActionRegistry";
import { requestManagedRecovery } from "@/lib/workspace/pane/paneMenuSignals";
import { useAgentHostBuildStore } from "@/lib/agents/agentHostBuildRead";
import { useStore } from "@/store";
import {
	hmuxSessionMetadataFixture,
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { seedAgentHostBuild } from "@/test/agentHostBuildFixtures";
import type { AgentActivity, Project } from "@/types";

vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@/lib/workspace/window/windows", () => ({
	openAgentSessionWindow: vi.fn(),
}));
vi.mock("@/lib/ipc", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc")>()),
	listConversations: vi.fn().mockResolvedValue([]),
}));

import { AgentExitedSessionSurface } from "./AgentExitedSessionSurface";
import { AgentStatusCard } from "./AgentStatusCard";
import { useManagedRecoveryRequest } from "./useManagedRecoveryRequest";

const agent = managedAgentFixture({
	id: "agent-1",
	displayName: "Fix the build",
	conversationId: "conversation-1",
});
const binding = agent.runtimeBinding;
const paneId = "agent:agent-1";
const healthId = hmuxPaneHealthId(undefined, paneId);
const resume = vi.fn(async () => {});

/** The card as NativeAgentPanel composes it. */
function Card({
	activity = "exited",
	resuming = false,
	authoritativeExit = true,
	recovery,
}: {
	activity?: AgentActivity;
	resuming?: boolean;
	authoritativeExit?: boolean;
	recovery?: Partial<TerminalAttachRecovery>;
}) {
	const recoveryRequest = useManagedRecoveryRequest(paneId, binding);
	return (
		<AgentStatusCard
			agent={agent}
			paneId={paneId}
			view="terminal"
			message={(usual) => (
				<AgentExitedSessionSurface
					agentId={agent.id}
					panelId={paneId}
					binding={binding}
					activity={activity}
					authoritativeExit={authoritativeExit}
					attachRecovery={{
						intent: "resume",
						ownerKey: "runtime-1",
						context: "agent=agent-1",
						resume,
						transitioning: resuming,
						...recovery,
					}}
					resuming={resuming}
					recoveryRequest={recoveryRequest}
					structuredAttachRecoveryVisible={false}
					placement="card"
					fallback={usual}
				/>
			)}
		/>
	);
}

function metadata(session: Partial<HmuxSessionSummary> | undefined) {
	useStore.setState({
		hmuxSessionMetadata: session ? hmuxSessionMetadataFixture(session) : {},
	});
}

const usualHint = () =>
	screen.queryByText(t("workspace.statusCard.enlargeForTerminal"));
const button = (name: string) =>
	screen.queryByRole("button", { name: t(name) });
/** Nothing on a card may lie over the card itself. */
const covers = () =>
	[...document.querySelectorAll('[data-slot="agent-status-card"] *')].filter(
		(element) => /(^|\s)(absolute|fixed)(\s|$)/.test(element.className),
	);

let recovery: HmuxPaneRecovery | undefined;
beforeEach(() => {
	useAgentHostBuildStore.setState({ backends: {} });
	useStore.setState({
		agents: [agent],
		projects: [{ id: "project-1", name: "repo", path: "/repo" }] as Project[],
		agentActivity: { [agent.id]: "exited" },
		sessionActivity: {},
	});
	useAgentAttention.setState({ displayStates: { [agent.id]: "exited" } });
	metadata({ lifecycle: "exited", health: "exited" });
});
afterEach(() => {
	cleanup();
	recovery?.end();
	recovery = undefined;
	clearHmuxPaneHealth(healthId);
	vi.clearAllMocks();
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	resetAgentUpdateRunForTest();
	useBackendCompatibilityStore.setState({ localBackend: null });
});

/** Update agents restarting this card's agent on 0.2.150; the restart's
 * answer comes when the test gives it. */
async function updating() {
	let answer!: (state: AgentUpdateRowState) => void;
	startAgentUpdate(
		[
			{
				agentId: agent.id,
				sessionId: agent.sessionId,
				name: "Fix the build",
				profileId: "local",
				fromVersion: "0.2.142",
				toVersion: "0.2.150",
			},
		],
		{
			update: () => new Promise((resolve) => (answer = resolve)),
			check: async () => ({ kind: "updated" }),
			startAgain: async () => ({ kind: "updated" }),
			host: () => ({ resting: { kind: "ready", scheduled: false } }),
			asks: () => ({}),
			setAsk: () => {},
			message: async () => "sent",
			restartAnswered: () => {},
			focused: () => new Set(),
			watchHosts: () => () => {},
			tick: () => () => {},
			now: () => 0,
		},
	);
	await act(async () => {});
	return (state: AgentUpdateRowState) =>
		act(async () => {
			answer(state);
		});
}
const updateLine = () =>
	screen.queryByText(t("agents.update.paneUpdating", { version: "0.2.150" }));

describe("a status card whose agent is gone", () => {
	it("says the agent's session is gone in place of its usual line, with Resume", async () => {
		render(<Card />);
		expect(screen.getByText("Fix the build")).toBeTruthy();
		expect(screen.getByRole("status").textContent).toContain(
			t("sessions.recovery.ended"),
		);
		expect(usualHint()).toBeNull();
		expect(button("terminal.largeView.open")).toBeNull();
		expect(covers()).toEqual([]);
		await act(async () => button("terminal.recovery.resume")?.click());
		expect(resume).toHaveBeenCalledOnce();
	});

	it("goes back to its usual line once the agent is there", () => {
		const view = render(<Card />);
		metadata({
			lifecycle: "ready",
			health: "current_healthy",
			inputAllowed: true,
		});
		view.rerender(<Card activity="waiting" />);
		expect(screen.queryByRole("status")).toBeNull();
		expect(usualHint()).toBeTruthy();
		expect(button("terminal.largeView.open")).toBeTruthy();
	});

	it.each([
		[
			"an exit the Host reported",
			"exited",
			{ lifecycle: "exited", health: "exited" },
		],
		[
			"a Host confirmed dead before any exit was seen",
			"connecting",
			{
				lifecycle: "unavailable",
				health: "stale_transport",
				inputAllowed: false,
				hostProcessAlive: false,
			},
		],
		["a session nothing reported yet", "connecting", undefined],
	] as const)(
		"says it is being brought back while Dure does that itself: %s",
		(_name, activity, session) => {
			metadata(session);
			useStore.setState({ agentActivity: { [agent.id]: activity } });
			render(<Card activity={activity} authoritativeExit={false} />);
			act(() => {
				recovery = beginHmuxPaneRecovery(healthId, "automatic_reboot_recovery");
			});
			expect(screen.getByRole("status").textContent).toBe(
				t("terminal.recovery.resuming"),
			);
			expect(usualHint()).toBeNull();
			// The row is the only thing left to press.
			expect(screen.getAllByRole("button")).toHaveLength(1);
			expect(covers()).toEqual([]);
		},
	);

	it("asks for Resume again when Dure could not bring it back", () => {
		render(<Card />);
		act(() => {
			recovery = beginHmuxPaneRecovery(healthId, "automatic_reboot_recovery");
		});
		expect(button("terminal.recovery.resume")).toBeNull();
		act(() => recovery?.fail("automatic_reboot_recovery_failed"));
		expect(button("terminal.recovery.resume")).toBeTruthy();
		expect(screen.getByRole("status").textContent).toContain(
			t("sessions.recovery.ended"),
		);
	});

	it("says so while the person's own Resume runs, and why when it failed", async () => {
		resume.mockRejectedValueOnce(new Error("refused"));
		const view = render(<Card />);
		view.rerender(<Card resuming />);
		expect(screen.getByRole("status").textContent).toBe(
			t("terminal.recovery.resuming"),
		);
		view.rerender(<Card />);
		await act(async () => button("terminal.recovery.resume")?.click());
		// One message: the failure stands in for the line above its button.
		expect(screen.getByText(t("terminal.recovery.resumeFailed"))).toBeTruthy();
		expect(screen.queryByText(t("sessions.recovery.ended"))).toBeNull();
		expect(button("terminal.recovery.resume")).toBeTruthy();
	});

	it("says that it is refreshed in its one line, whatever else it had to say", () => {
		render(<Card />);
		let finish!: () => void;
		act(() => {
			finish = beginPaneActionProgress(paneId, "rehost");
		});
		expect(screen.getByText("Fix the build")).toBeTruthy();
		expect(
			screen.getAllByRole("status").map((line) => line.textContent),
		).toEqual([t("workspace.rehost.progress")]);
		expect(button("terminal.recovery.resume")).toBeNull();
		expect(usualHint()).toBeNull();
		act(finish);
		expect(button("terminal.recovery.resume")).toBeTruthy();
	});

	it("says that Update agents restarts it in its one line, until the restart is answered", async () => {
		render(<Card />);
		const answer = await updating();
		expect(
			screen.getAllByRole("status").map((line) => line.textContent),
		).toEqual([t("agents.update.paneUpdating", { version: "0.2.150" })]);
		expect(button("terminal.recovery.resume")).toBeNull();

		// A start that failed shows the card's own way back at once.
		await answer({ kind: "start_failed", cause: "start" });
		expect(updateLine()).toBeNull();
		expect(button("terminal.recovery.resume")).toBeTruthy();
	});

	it("says that its pane moves it to a newer Dure until that request settles", () => {
		useBackendCompatibilityStore.setState({
			localBackend: {
				profileId: "local",
				remote: null,
				kind: "current",
				version: "0.2.150",
			},
		});
		useStore.setState({
			projects: [
				{
					id: "project-1",
					name: "repo",
					path: "/repo",
					kind: "local",
					isRepo: true,
				},
			] as Project[],
			agentActivity: { [agent.id]: "waiting" },
		});
		// Its backend lists its Host on 0.2.142; the pane reads it as live.
		metadata({ lifecycle: "ready", inputAllowed: true });
		seedAgentHostBuild(agent, "0.2.142");
		render(<Card activity="waiting" />);
		expect(updateLine()).toBeNull();

		// The pane's Update to 0.2.150, or its Refresh: the same request.
		let finish!: () => void;
		act(() => {
			finish = beginPaneActionProgress(paneId, "rehost");
		});
		expect(
			screen.getAllByRole("status").map((line) => line.textContent),
		).toEqual([t("agents.update.paneUpdating", { version: "0.2.150" })]);
		// The new Host is recorded a moment before the request settles.
		act(() =>
			useStore.setState({
				agents: [
					{
						...agent,
						runtimeBinding: {
							...managedBindingFixture(),
							stopFence: stopFenceFixture({ terminalEpoch: "terminal-2" }),
						},
					},
				],
			}),
		);
		expect(updateLine()).toBeTruthy();
		act(finish);
		expect(updateLine()).toBeNull();
		expect(screen.queryByRole("status")).toBeNull();
	});

	it("says nothing of the update while the agent still runs its old session", async () => {
		useStore.setState({ agentActivity: { [agent.id]: "working" } });
		render(<Card activity="working" />);
		await updating();
		expect(updateLine()).toBeNull();
	});

	it("says why when a Refresh asked for on the card failed", async () => {
		metadata({
			lifecycle: "unavailable",
			health: "stale_transport",
			inputAllowed: false,
		});
		useStore.setState({ agentActivity: { [agent.id]: "working" } });
		const unregister = registerPaneActions({
			paneId,
			owner: {},
			actions: {
				// As the pane header's own Refresh does it: rehosting, then refused.
				refresh: async () => {
					const finish = beginPaneActionProgress(paneId, "rehost");
					await Promise.resolve();
					finish();
					throw new Error("store busy");
				},
			},
		});
		render(<Card activity="working" authoritativeExit={false} />);
		await act(async () => button("agents.restart.action")?.click());
		expect(screen.getByText(/store busy/)).toBeTruthy();
		expect(button("agents.restart.action")).toBeTruthy();
		unregister();
	});

	it("keeps its usual line while the runtime of an agent that is there is replaced", () => {
		metadata({
			lifecycle: "ready",
			health: "current_healthy",
			inputAllowed: true,
		});
		useStore.setState({ agentActivity: { [agent.id]: "waiting" } });
		render(<Card activity="waiting" resuming />);
		expect(screen.queryByRole("status")).toBeNull();
		expect(usualHint()).toBeTruthy();
	});

	it("lays the Host's reconnecting notice and the conversation choice into the card", async () => {
		metadata({
			lifecycle: "unavailable",
			health: "stale_transport",
			inputAllowed: false,
		});
		useStore.setState({ agentActivity: { [agent.id]: "working" } });
		render(<Card activity="working" authoritativeExit={false} />);
		expect(screen.getByRole("status").textContent).toContain(
			t("sessions.recovery.reconnecting"),
		);
		expect(button("agents.restart.action")).toBeTruthy();
		expect(usualHint()).toBeNull();
		expect(covers()).toEqual([]);

		await act(async () => requestManagedRecovery(paneId));
		expect(button("common.newConversation")).toBeTruthy();
		expect(screen.queryByText(t("sessions.recovery.reconnecting"))).toBeNull();
		expect(covers()).toEqual([]);
	});
});
