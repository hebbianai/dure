// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkDirectConversation } from "@/components/work/WorkDirectConversation";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import {
	hmuxManagedBinding,
	remoteHmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";
import { useWorkPersonalTerminalStore } from "@/lib/work/workPersonalTerminalStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";
import { managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";
import type { Agent, Project, SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({
	createLocalShellSession: vi.fn(),
	createRemoteHmuxShellSession: vi.fn(),
	stopManaged: vi.fn(),
	terminateStandalone: vi.fn(),
	departRemoteHmuxPaneExplicitly: vi.fn(),
	terminalViewProps: vi.fn(),
}));

vi.mock("@/lib/workspace/dock/localTerminal", async (importOriginal) => {
	const actual =
		await importOriginal<typeof import("@/lib/workspace/dock/localTerminal")>();
	return {
		...actual,
		createLocalShellSession: (req: unknown) =>
			mocks.createLocalShellSession(req),
	};
});

vi.mock(
	"@/lib/hmux/remote/remoteHmuxTerminalSession",
	async (importOriginal) => {
		const actual =
			await importOriginal<
				typeof import("@/lib/hmux/remote/remoteHmuxTerminalSession")
			>();
		return {
			...actual,
			createRemoteHmuxShellSession: (req: unknown) =>
				mocks.createRemoteHmuxShellSession(req),
		};
	},
);

vi.mock("@/lib/hmux/hmuxPaneRetirement", async (importOriginal) => {
	const actual =
		await importOriginal<typeof import("@/lib/hmux/hmuxPaneRetirement")>();
	return {
		...actual,
		departRemoteHmuxPaneExplicitly: (...args: unknown[]) =>
			mocks.departRemoteHmuxPaneExplicitly(...args),
	};
});

vi.mock("@/lib/ipc", async (importOriginal) => {
	const actual = await importOriginal<typeof import("@/lib/ipc")>();
	return {
		...actual,
		hmux: {
			...actual.hmux,
			stopManaged: (...args: unknown[]) => mocks.stopManaged(...args),
			terminateStandalone: (...args: unknown[]) =>
				mocks.terminateStandalone(...args),
		},
	};
});

vi.mock("@/components/terminal/TerminalView", () => ({
	TerminalView: (props: {
		sessionId: string;
		surfaceId?: string;
		runtimeWorkingDirectory?: string;
		binding?: { runtime: string; source: string; hostId?: string };
	}) => {
		mocks.terminalViewProps(props);
		return (
			<div
				data-testid="personal-terminal-view"
				data-session-id={props.sessionId}
				data-surface-id={props.surfaceId ?? ""}
				data-cwd={props.runtimeWorkingDirectory ?? ""}
				data-source={props.binding?.source ?? ""}
				data-host-id={props.binding?.hostId ?? ""}
			>
				{`terminal:${props.sessionId}`}
			</div>
		);
	},
}));

vi.mock("@/components/work/WorkBackgroundWork", () => ({
	WorkBackgroundWork: () => null,
}));

vi.mock("@/components/work/WorkConversation", () => ({
	WorkConversation: ({ agent }: { agent: Agent }) => (
		<div data-testid="agent-work-session">{`agent:${agent.sessionId}`}</div>
	),
}));

const localProject: Project = {
	id: "proj-local",
	name: "dure",
	kind: "local",
	path: "/tmp/dure",
	isRepo: true,
};

const sshHost: SshHostConfig = {
	id: "ssh-dev",
	name: "Build Box",
	host: "build.example",
	port: 22,
	user: "dev",
	auth: "auto",
};

const remoteProject: Project = {
	id: "proj-remote",
	name: "dure-remote",
	kind: "ssh",
	sshHostId: sshHost.id,
	path: "/srv/dure",
	isRepo: true,
};

const localAgent: Agent = {
	id: "shared-id",
	name: "api-cleanup",
	provider: "claude",
	projectId: localProject.id,
	sessionId: "agent-sess-local",
	sessionKind: "pty",
	worktreePath: "/tmp/dure/.worktrees/api-cleanup",
	branch: "agent/api-cleanup",
	runtimeBinding: managedBindingFixture({
		source: "local",
		hostId: "local",
		backendProfileId: "local",
		sessionId: "agent-sess-local",
	}),
};

const remoteAgent: Agent = {
	id: "shared-id",
	name: "api-cleanup",
	provider: "claude",
	projectId: remoteProject.id,
	sessionId: "agent-sess-remote",
	sessionKind: "pty",
	worktreePath: "/srv/dure/.worktrees/api-cleanup",
	branch: "agent/api-cleanup",
	runtimeBinding: {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "ssh",
		hostId: sshHost.id,
		backendProfileId: sshHost.id,
		sessionId: "agent-sess-remote",
		workspaceId: "ws-remote",
		createIdempotencyKey: "create-agent-remote",
		commandBridgeNonce: "nonce-agent-remote",
	},
};

function directRow(profile: string, agent: Agent): WorkRow {
	return {
		key: `${profile}\n${agent.id}`,
		waits: false,
		agent: {
			id: agent.id,
			profile,
			managed: false,
			leads: false,
			needsPerson: false,
			session: "live",
			app: agent,
		},
		direct: {
			key: `${profile}\nc-${agent.id}`,
			conversation: `c-${agent.id}`,
			kind: "dm",
			with: [
				{
					principal: `p-${agent.id}`,
					kind: "agent",
					agentId: agent.id,
					name: agent.name,
				},
			],
			newest: {
				seq: 1,
				atMs: 1000,
				author: `p-${agent.id}`,
				text: "Ready for review",
				files: 0,
			},
			unread: 0,
			lastReadSeq: 1,
			source: { profile },
			notSent: false,
		},
	};
}

describe("WorkSideTerminal personal shell beside Work conversation (#3327)", () => {
	beforeEach(() => {
		localStorage.clear();
		mocks.createLocalShellSession.mockReset();
		mocks.createRemoteHmuxShellSession.mockReset();
		mocks.stopManaged.mockReset();
		mocks.terminateStandalone.mockReset();
		mocks.departRemoteHmuxPaneExplicitly.mockReset();
		mocks.terminalViewProps.mockReset();

		let localSeq = 0;
		mocks.createLocalShellSession.mockImplementation(
			async ({ cwd }: { cwd: string }) => {
				localSeq += 1;
				const sessionId = `personal-local-${localSeq}`;
				return {
					sessionId,
					workspaceId: "local-shell",
					cwd,
					binding: {
						...hmuxManagedBinding(sessionId, "local-shell"),
						createIdempotencyKey: `shell_${sessionId}`,
						stopFence: stopFenceFixture({ terminalEpoch: `ep-${localSeq}` }),
					},
					compensate: vi.fn(),
				};
			},
		);

		let remoteSeq = 0;
		mocks.createRemoteHmuxShellSession.mockImplementation(
			async ({ hostId, cwd, ownerId }: { hostId: string; cwd: string; ownerId: string }) => {
				remoteSeq += 1;
				const sessionId = `personal-remote-${remoteSeq}`;
				const workspaceId = `ws-remote-${remoteSeq}`;
				return {
					host: sshHost,
					target: { hostId },
					session: { sessionId, workspaceId },
					binding: remoteHmuxStandaloneBinding(
						sessionId,
						workspaceId,
						hostId,
						`bridge-${remoteSeq}`,
					),
					cwd,
					ownerId,
					depart: vi.fn(),
				};
			},
		);

		mocks.stopManaged.mockResolvedValue({ outcome: "stopped" });
		mocks.terminateStandalone.mockResolvedValue(undefined);
		mocks.departRemoteHmuxPaneExplicitly.mockResolvedValue({
			state: "eligible",
		});

		useWorkSideStore.setState({ byRow: new Map(), previewByRow: new Map() });
		useWorkPersonalTerminalStore.setState({
			records: new Map(),
			creating: new Map(),
			errors: new Map(),
			ending: new Set(),
		});
		useAgentAttention.setState({ displayStates: {} });
		useStore.setState({
			projects: [localProject, remoteProject],
			sshHosts: [sshHost],
			agents: [localAgent, remoteAgent],
		});
	});

	afterEach(() => {
		cleanup();
		useWorkSideStore.setState({ byRow: new Map(), previewByRow: new Map() });
		useWorkPersonalTerminalStore.setState({
			records: new Map(),
			creating: new Map(),
			errors: new Map(),
			ending: new Set(),
		});
	});

	it("opens a separate local personal shell with no Space open, hides on close, reattaches on reopen, and ends only the personal shell", async () => {
		const row = directRow("local", localAgent);
		render(
			<TooltipProvider>
				<WorkDirectConversation row={row} />
			</TooltipProvider>,
		);

		fireEvent.click(
			screen.getByRole("button", { name: t("work.conversation.openTerminal") }),
		);

		const aside = await screen.findByRole("complementary", {
			name: t("work.side.label"),
		});
		const terminal = await within(aside).findByTestId("personal-terminal-view");
		expect(terminal.getAttribute("data-session-id")).toBe("personal-local-1");
		expect(terminal.getAttribute("data-session-id")).not.toBe(
			localAgent.sessionId,
		);
		expect(terminal.getAttribute("data-cwd")).toBe(localAgent.worktreePath);
		expect(
			within(aside).getByText(t("common.backend.thisComputer")),
		).toBeTruthy();
		expect(within(aside).getByText(localAgent.worktreePath)).toBeTruthy();
		expect(mocks.createLocalShellSession).toHaveBeenCalledTimes(1);

		// Closing the side panel hides the shell without ending it.
		fireEvent.click(
			within(aside).getByRole("button", { name: t("common.close") }),
		);
		expect(
			screen.queryByRole("complementary", { name: t("work.side.label") }),
		).toBeNull();
		expect(mocks.stopManaged).not.toHaveBeenCalled();

		// Reopening reattaches to the exact same personal shell.
		fireEvent.click(
			screen.getByRole("button", { name: t("work.conversation.openTerminal") }),
		);
		const reopened = await screen.findByTestId("personal-terminal-view");
		expect(reopened.getAttribute("data-session-id")).toBe("personal-local-1");
		expect(mocks.createLocalShellSession).toHaveBeenCalledTimes(1);

		// Show its work remains untouched on the Work tab.
		const asideReopened = screen.getByRole("complementary", {
			name: t("work.side.label"),
		});
		fireEvent.click(
			within(asideReopened).getByRole("tab", {
				name: t("work.side.tab.work"),
			}),
		);
		expect(within(asideReopened).getByTestId("agent-work-session").textContent).toBe(
			`agent:${localAgent.sessionId}`,
		);

		// Switch back to Terminal tab and explicitly end ONLY the personal shell.
		fireEvent.click(
			within(asideReopened).getByRole("tab", {
				name: t("work.side.tab.terminal"),
			}),
		);
		fireEvent.click(
			within(asideReopened).getByRole("button", {
				name: t("work.side.terminal.end"),
			}),
		);
		await waitFor(() => {
			expect(mocks.stopManaged).toHaveBeenCalledTimes(1);
		});
		expect(mocks.stopManaged.mock.calls[0]?.[1]).toBe("personal-local-1");
		expect(mocks.stopManaged.mock.calls[0]?.[1]).not.toBe(
			localAgent.sessionId,
		);
		expect(
			within(asideReopened).getByText(t("work.side.terminal.ended")),
		).toBeTruthy();
	});

	it("isolates same-ID agents on different computers and keeps server identity without local fallback on route drop", async () => {
		const localRow = directRow("local", localAgent);
		const remoteRow = directRow(sshHost.id, remoteAgent);
		const { rerender } = render(
			<TooltipProvider>
				<WorkDirectConversation row={localRow} />
			</TooltipProvider>,
		);

		fireEvent.click(
			screen.getByRole("button", { name: t("work.conversation.openTerminal") }),
		);
		expect(
			(await screen.findByTestId("personal-terminal-view")).getAttribute(
				"data-session-id",
			),
		).toBe("personal-local-1");

		// Switch to same-ID remote agent: side panel is still closed for the remote row.
		rerender(
			<TooltipProvider>
				<WorkDirectConversation row={remoteRow} />
			</TooltipProvider>,
		);
		expect(
			screen.queryByRole("complementary", { name: t("work.side.label") }),
		).toBeNull();

		// Open personal shell on the remote server.
		fireEvent.click(
			screen.getByRole("button", { name: t("work.conversation.openTerminal") }),
		);
		const remoteTerminal = await screen.findByTestId("personal-terminal-view");
		expect(remoteTerminal.getAttribute("data-session-id")).toBe(
			"personal-remote-1",
		);
		expect(remoteTerminal.getAttribute("data-source")).toBe("ssh");
		expect(remoteTerminal.getAttribute("data-host-id")).toBe(sshHost.id);
		expect(screen.getByText(sshHost.name)).toBeTruthy();
		expect(screen.getByText(remoteAgent.worktreePath)).toBeTruthy();

		// Simulate SSH host disappearing: original server session identity stays
		// mounted with a server-unavailable notice, and NO local fallback is opened.
		useStore.setState({ sshHosts: [] });
		rerender(
			<TooltipProvider>
				<WorkDirectConversation row={remoteRow} />
			</TooltipProvider>,
		);
		expect(
			screen.getByTestId("personal-terminal-view").getAttribute(
				"data-session-id",
			),
		).toBe("personal-remote-1");
		expect(
			screen.getByTestId("personal-terminal-view").getAttribute("data-host-id"),
		).toBe(sshHost.id);
		expect(
			screen.getByText(
				t("work.side.terminal.serverUnavailable", { computer: sshHost.name }),
			),
		).toBeTruthy();
		expect(mocks.createLocalShellSession).toHaveBeenCalledTimes(1);

		// Switching back to the local same-ID agent still shows the local shell.
		rerender(
			<TooltipProvider>
				<WorkDirectConversation row={localRow} />
			</TooltipProvider>,
		);
		expect(
			screen.getByTestId("personal-terminal-view").getAttribute(
				"data-session-id",
			),
		).toBe("personal-local-1");
	});

	it("restoring a Terminal panel never spontaneously creates a second shell", () => {
		const row = directRow("local", localAgent);
		useWorkSideStore.getState().openTab(row.key, "terminal");
		render(
			<TooltipProvider>
				<WorkDirectConversation row={row} />
			</TooltipProvider>,
		);
		expect(mocks.createLocalShellSession).not.toHaveBeenCalled();
		expect(
			screen.getByRole("button", { name: t("work.side.terminal.open") }),
		).toBeTruthy();
	});
});
