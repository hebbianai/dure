// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { activityLabel } from "@/components/agents/StatusBits";
import { AgentLargeViewSourceProxy } from "@/components/workspace/AgentLargeViewSourceProxy";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { applyingRestartFixture } from "@/test/managedRehostFixtures";
import { useStore } from "@/store";
import {
	agentFixture,
	hmuxSessionMetadataFixture,
	managedAgentFixture,
} from "@/test/agentFixtures";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type { Agent, Project } from "@/types";

const mocks = vi.hoisted(() => ({
	openAgentSessionWindow: vi.fn(),
	largeWindowOpen: false,
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
	getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@/lib/workspace/window/windows", () => ({
	openAgentSessionWindow: mocks.openAgentSessionWindow,
}));
vi.mock("@/lib/workspace/window/agentSessionWindowSource", () => ({
	agentSessionSourceIsOpen: () => mocks.largeWindowOpen,
	subscribeAgentSessionSourcePresence: () => () => {},
}));
vi.mock("@/components/workspace/WorkspaceRuntimeContext", () => ({
	useWorkspaceRuntimeDesktopId: () => "desktop-1",
}));

import { ChatStatusCardMessage } from "@/components/agents/chat/ChatStatusCardMessage";
import { SessionRecoveryMessage } from "@/components/terminal/structured/SessionRecoveryMessage";
import { AgentStatusCard } from "./AgentStatusCard";

const agent = managedAgentFixture({
	id: "agent-1",
	displayName: "Fix the build",
	branch: "fix/build",
});

function seedAttention(
	attention: Partial<ReturnType<typeof useAgentAttention.getState>>,
) {
	useAgentAttention.setState({
		...useAgentAttention.getInitialState(),
		...attention,
	});
}

function card(cardAgent: Agent = agent, view: "terminal" | "conversation" = "terminal") {
	return render(
		<AgentStatusCard agent={cardAgent} paneId="pane-1" view={view}>
			<span data-testid="pane-control" />
		</AgentStatusCard>,
	);
}

beforeEach(() => {
	mocks.largeWindowOpen = false;
	useStore.setState({
		agents: [agent],
		projects: [{ id: "project-1", name: "repo", path: "/repo" }] as Project[],
		hmuxSessionMetadata: {},
		sessionActivity: { "session-1": { text: "Fix the\nflaky test" } },
		sessionAgentRuntimeState: {},
	});
});

afterEach(() => {
	cleanup();
	setLang("ko");
	vi.clearAllMocks();
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
});

describe("AgentStatusCard", () => {
	it("says who the agent is, what it is doing and where, from structured facts", () => {
		seedAttention({ displayStates: { "agent-1": "working" } });
		card();
		const row = screen.getByRole("button", { name: /Fix the build/ });
		expect(row.getAttribute("data-variant")).toBe("card");
		expect(row.textContent).toContain(
			[activityLabel("working"), "repo", "fix/build"].join(" · "),
		);
		expect(row.textContent).toContain(
			t("agents.row.asked", { prompt: "Fix the flaky test" }),
		);
		expect(
			screen.getByText(t("workspace.statusCard.enlargeForTerminal")),
		).toBeTruthy();
		// The pane's own hidden controls stay mounted in the card.
		expect(screen.getByTestId("pane-control")).toBeTruthy();
	});

	it("keeps the project and branch without Exited until the held restart clears", () => {
		vi.useFakeTimers();
		try {
			seedAttention({ displayStates: { [agent.id]: "exited" } });
			useStore.setState({
				agentActivity: { [agent.id]: "exited" },
				agentRuntimeLaunchPresentation: applyingRestartFixture(agent),
			});
			card();
			const row = () => screen.getByRole("button", { name: /Fix the build/ });
			const finish = { name: t("agents.restart.finish") };
			act(() => { vi.advanceTimersByTime(29_999); });
			expect(row().textContent).toContain("repo · fix/build");
			expect(row().textContent).not.toContain(activityLabel("exited"));
			expect(screen.getByText(t("agents.restart.restarting"))).toBeTruthy();
			expect(screen.queryByRole("button", finish)).toBeNull();
			act(() => { vi.advanceTimersByTime(1); });
			expect(row().textContent).toContain("repo · fix/build");
			expect(row().textContent).not.toContain(activityLabel("exited"));
			expect(screen.getByText(t("agents.restart.unfinished"))).toBeTruthy();
			expect(screen.getByRole("button", finish)).toBeTruthy();
			act(() => useStore.setState({ agentRuntimeLaunchPresentation: {} }));
			expect(row().textContent).toContain(activityLabel("exited"));
		} finally {
			cleanup();
			useStore.setState({ agentActivity: {}, agentRuntimeLaunchPresentation: {} });
			vi.useRealTimers();
		}
	});

	it("reports why a person is needed, the same way Next up does", () => {
		const now = Date.now();
		useStore.setState({
			hmuxSessionMetadata: hmuxSessionMetadataFixture({
				failure: {
					correlationId: "failure_1",
					sessionId: "session-1",
					workspaceId: "workspace-1",
					terminalEpoch: "terminal-1",
					code: "provider_exited_at_sign_in",
					phase: "conversation_identity",
					summary: "Managed provider exited at its sign-in screen.",
					exitKind: "normal",
					exitCode: 0,
					occurredUnixMs: String(now - 60_000),
					retryPosture: "never",
				},
			}),
		});
		seedAttention({ displayStates: { "agent-1": "exited" } });
		card();
		expect(
			screen.getByRole("button", { name: /Fix the build/ }).textContent,
		).toContain(t("agents.row.signInExit"));
	});

	it("says where a signed-out provider waits for its sign-in", () => {
		seedAttention({
			displayStates: { "agent-1": "signedOut" },
			episodeKinds: { "agent-1": "signIn" },
		});
		card();
		const row = screen.getByRole("button", { name: /Fix the build/ });
		expect(row.textContent).toContain(activityLabel("signedOut"));
		expect(row.textContent).toContain(
			t("agents.row.terminalWait.auth", { app: PROVIDERS[agent.provider].label }),
		);
	});

	it("shows a result nobody has looked at, and only that", () => {
		seedAttention({
			displayStates: { "agent-1": "waiting" },
			// A turn this window watched finish, which nobody has read.
			turns: { "agent-1": { terminalEpoch: "terminal-1", completed: 1 } },
			watchedFinishes: { "agent-1": "terminal-1" },
			episodeKinds: { "agent-1": "done" },
		});
		card();
		const row = screen.getByRole("button", { name: /Fix the build/ });
		expect(row.textContent).toContain(t("agents.row.result"));

		act(() => useAgentAttention.getState().ack("agent-1"));
		expect(row.textContent).not.toContain(t("agents.row.result"));
		expect(row.textContent).toContain(activityLabel("waiting"));
	});

	it("opens the agent's large window for this pane from the row or the button", () => {
		seedAttention({ displayStates: { "agent-1": "waiting" } });
		card();
		fireEvent.click(
			screen.getByRole("button", { name: t("terminal.largeView.open") }),
		);
		fireEvent.click(screen.getByRole("button", { name: /Fix the build/ }));
		expect(mocks.openAgentSessionWindow).toHaveBeenCalledTimes(2);
		expect(mocks.openAgentSessionWindow).toHaveBeenCalledWith(
			"agent-1",
			"Fix the build",
			"desktop-1:pane-1",
		);
	});

	it("offers to bring the large window forward while it presents this pane", () => {
		mocks.largeWindowOpen = true;
		card();
		expect(
			screen.getByRole("button", { name: t("terminal.largeView.bringToFront") }),
		).toBeTruthy();
	});

	// English says both with the same words, so only the others can tell.
	it.each(["ko", "ja", "zh", "es", "fr", "pt"] as const)(
		"says what its button does, not the source pane's notice that the window is open (%s)",
		async (lang) => {
			await ensureLangLoaded(lang);
			setLang(lang);
			card();
			const action = screen.getByRole("button", {
				name: t("terminal.largeView.open"),
			}).textContent;
			cleanup();
			render(
				<AgentLargeViewSourceProxy
					agentId="agent-1"
					sourcePaneOwnerId="desktop-1:pane-1"
				/>,
			);
			const notice = screen.getByText(t("terminal.largeView.openNotice")).textContent;
			expect(action).not.toBe(notice);
		},
	);

	it("shows only the hint for an agent the large window cannot present", () => {
		const unbound = agentFixture({ id: "agent-1", displayName: "Fix the build" });
		useStore.setState({ agents: [unbound] });
		card(unbound, "conversation");
		expect(
			screen.queryByRole("button", { name: t("terminal.largeView.open") }),
		).toBeNull();
		// Nothing opens from the card, so it is no button to press.
		expect(screen.queryByRole("button", { name: /Fix the build/ })).toBeNull();
		expect(screen.getByText("Fix the build")).toBeTruthy();
		expect(mocks.openAgentSessionWindow).not.toHaveBeenCalled();
		expect(
			screen.getByText(t("workspace.statusCard.enlargeForConversation")),
		).toBeTruthy();
	});

	it("gives the room of its inset to what it says where it is narrowest", () => {
		render(
			<AgentStatusCard
				agent={agent}
				paneId="pane-1"
				view="terminal"
				message={(usual) => (
					<>
						<p>Message</p>
						{usual}
					</>
				)}
			>
				<span>Control</span>
			</AgentStatusCard>,
		);
		const container = (element: Element) =>
			element.closest(".\\@container")?.getAttribute("data-slot");
		const inset = screen.getByText("Message").closest(".px-3");
		expect(inset?.className).toContain("@max-[150px]:px-0");
		expect(inset && container(inset)).toBe("agent-status-card");
		// Those that reach out of the inset stop doing so with it.
		for (const label of [t("terminal.largeView.open"), "Control"]) {
			const reach = screen.getByText(label).closest(".-mx-2");
			expect(reach?.className).toContain("@max-[150px]:mx-0");
			expect(inset?.contains(reach)).toBe(true);
		}
		expect(
			container(screen.getByRole("button", { name: t("terminal.largeView.open") })),
		).toBe("agent-status-card");
	});

	it.each([
		["its own line", undefined, t("terminal.largeView.open")],
		[
			"a session's message",
			<SessionRecoveryMessage
				key="session"
				placement="card"
				copy={{ pane: "Gone", card: "Gone" }}
				actions={[
					{
						name: "recreate_worktree",
						label: "Recreate worktree and resume",
						run: async () => undefined,
					},
				]}
				details=""
				detailsOpen={false}
				onDetailsOpenChange={() => {}}
			/>,
			"Recreate worktree and resume",
		],
		[
			"a conversation's message",
			<ChatStatusCardMessage
				key="conversation"
				session={{ phase: "error" } as AgentChatSessionView}
				locked={false}
				fallback={null}
			/>,
			t("common.retry"),
		],
	])("lets the label of the button of %s wrap", (_, message, name) => {
		render(
			<AgentStatusCard
				agent={agent}
				paneId="pane-1"
				view="terminal"
				message={message && (() => message)}
			/>,
		);
		expect(screen.getByRole("button", { name }).className).toContain(
			"whitespace-normal",
		);
	});
});
