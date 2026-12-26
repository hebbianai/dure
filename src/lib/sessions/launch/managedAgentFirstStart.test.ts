import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Agent, AgentRuntimeBindingV1 } from "@/types";

const mocks = vi.hoisted(() => ({
	begin: vi.fn(),
	recordEnd: vi.fn(),
	stop: vi.fn(),
	openAgentPanel: vi.fn(),
	getDockview: vi.fn(),
	openTerminal: vi.fn(),
	prepareRemoteAccountLogin: vi.fn(),
	resolveRemoteSession: vi.fn(),
	resolvePane: vi.fn(async (panelId: string) => ({
		desktopId: "desktop-1",
		panelId,
	})),
}));

vi.mock("@/lib/hmux/remote/remoteHmuxControllerResolution", () => ({
	resolveRemoteHmuxStandaloneController: mocks.resolveRemoteSession,
}));

vi.mock("@/lib/sessions/launch/managedRuntimeEnsure", () => ({
	beginManagedRuntimeEnsure: mocks.begin,
}));
vi.mock("@/lib/sessions/managed/managedAgentStop", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/sessions/managed/managedAgentStop")
	>()),
	recordRemoteSessionEnd: mocks.recordEnd,
	stopManagedAgentProvider: mocks.stop,
}));
vi.mock("@/lib/sessions/managed/managedAgentRuntime", () => ({
	MANAGED_BOOTSTRAP_GEOMETRY: { columns: 120, rows: 30 },
}));
vi.mock("@/lib/workspace/dock", () => ({
	openAgentPanel: mocks.openAgentPanel,
	resolvePaneById: mocks.resolvePane,
}));
vi.mock("@/lib/workspace/dock/dockRegistry", () => ({
	getDockview: mocks.getDockview,
}));
vi.mock("@/lib/workspace/dock/terminalOpen", () => ({
	openTerminal: mocks.openTerminal,
}));
vi.mock("@/lib/agents/remoteAccountOverlay", async (importOriginal) => {
	const actual =
		await importOriginal<typeof import("@/lib/agents/remoteAccountOverlay")>();
	return {
		...actual,
		prepareRemoteAccountLogin: mocks.prepareRemoteAccountLogin,
	};
});

import { HmuxStructuredTerminalAttachError } from "@/lib/hmux/failure/structuredTerminalAttachFailure";
import {
	managedAgentAwaitsFirstStart,
	remoteAgentStartsFreshHere,
	resumeAgentPanel,
	startEndedRemoteAgent,
	startAgentFirstSessionInPane,
	startManagedAgentFirstSession,
} from "@/lib/sessions/launch/managedAgentFirstStart";
import { ManagedSessionAbsentError } from "@/lib/sessions/managed/managedAgentStop";
import { getHmuxPaneHealth } from "@/lib/terminal/hmuxPaneHealthStore";
import { hmuxPaneHealthId } from "@/lib/terminal/terminalHealth";
import { useStore } from "@/store";
import {
	agentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";

const sshBinding = {
	schemaVersion: 1,
	runtime: "hmux_managed_v1",
	source: "ssh",
	hostId: "host-1",
	sessionId: "agent-1",
	workspaceId: "project-1",
	createIdempotencyKey: "create-1",
	commandBridgeNonce: "bridge-1",
} as const satisfies AgentRuntimeBindingV1;

function agentWith(runtimeBinding?: AgentRuntimeBindingV1): Agent {
	return agentFixture({
		id: "agent-1",
		sessionId: "agent-1",
		sessionKind: "ssh",
		worktreePath: "/srv/repo/.worktrees/agent-1",
		runtimeBinding,
	});
}

/** A create that fails when it is asked for. A receipt rejected in advance
 * would count as unhandled while the start is still on its way to it. */
const createFails = (cause: unknown) => () => ({
	source: "ssh",
	receipt: Promise.reject(cause),
});

const neverStarted = agentWith(sshBinding);
const started = agentWith({ ...sshBinding, stopFence: stopFenceFixture() });

describe("an Agent whose session was never created", () => {
	beforeEach(() => {
		mocks.begin.mockReset();
		useStore.setState({ agents: [] });
	});

	it.each([
		["an SSH binding without a Host generation", true, neverStarted],
		["an SSH binding with its Host generation", false, started],
		[
			"a local binding without a Host generation or a conversation",
			true,
			agentWith(managedBindingFixture()),
		],
		[
			"a local fork, whose first command is still to run",
			true,
			{
				...agentWith(managedBindingFixture()),
				conversationId: "conversation-fork",
				pendingCmd: "codex fork conversation-source",
			},
		],
		[
			"a local binding whose conversation Resume brings back",
			false,
			{
				...agentWith(managedBindingFixture()),
				conversationId: "conversation-1",
			},
		],
		[
			"a local binding with its Host generation",
			false,
			agentWith(managedBindingFixture({ stopFence: stopFenceFixture() })),
		],
		[
			"a standalone binding",
			false,
			agentWith({
				schemaVersion: 1,
				runtime: "hmux_standalone_v1",
				source: "local",
				hostId: "local",
				sessionId: "s",
				workspaceId: "w",
			}),
		],
		["no binding", false, agentWith(undefined)],
	])("%s awaits a first start: %s", (_name, awaits, agent) => {
		expect(managedAgentAwaitsFirstStart(agent)).toBe(awaits);
	});

	it("starts the registered Agent through its binding's adapter, with Add Agent's geometry", async () => {
		useStore.setState({ agents: [neverStarted] });
		let commit!: () => void;
		mocks.begin.mockReturnValue({
			source: "ssh",
			receipt: new Promise<void>((resolve) => {
				commit = resolve;
			}),
		});

		const start = startManagedAgentFirstSession(neverStarted.id);
		let settled = false;
		void start.then(() => {
			settled = true;
		});
		await Promise.resolve();
		expect(mocks.begin).toHaveBeenCalledExactlyOnceWith(neverStarted, {
			columns: 120,
			rows: 30,
		});
		expect(settled).toBe(false);
		commit();
		await expect(start).resolves.toBe(true);
		expect(useStore.getState().agents).toEqual([neverStarted]);
	});

	it("starts a local Agent whose session was never created", async () => {
		const local = agentWith(managedBindingFixture());
		useStore.setState({ agents: [local] });
		mocks.begin.mockReturnValue({ source: "local", receipt: Promise.resolve() });

		await expect(startManagedAgentFirstSession(local.id)).resolves.toBe(true);
		expect(mocks.begin).toHaveBeenCalledExactlyOnceWith(local, {
			columns: 120,
			rows: 30,
		});
	});

	it("starts an SSH fork that says which conversation it starts from", async () => {
		const fork = {
			...neverStarted,
			pendingCmd: "claude --resume source --fork-session",
			forkedFromConversationId: "source",
		};
		useStore.setState({ agents: [fork] });
		mocks.begin.mockReturnValue({ source: "ssh", receipt: Promise.resolve() });
		await expect(startManagedAgentFirstSession(fork.id)).resolves.toBe(true);
		expect(mocks.begin).toHaveBeenCalledOnce();
	});

	it("refuses an older SSH fork that has only its command, and keeps it", async () => {
		const fork = { ...neverStarted, pendingCmd: "claude --resume source --fork-session" };
		useStore.setState({ agents: [fork] });
		await expect(startManagedAgentFirstSession(fork.id)).rejects.toThrow(
			"remote_fork_source_unknown",
		);
		expect(mocks.begin).not.toHaveBeenCalled();
		expect(useStore.getState().agents).toEqual([fork]);
	});

	it("reports the start's failure", async () => {
		useStore.setState({ agents: [neverStarted] });
		const missingCli = new Error("claude is not installed on the Host");
		mocks.begin.mockReturnValue({
			source: "ssh",
			receipt: Promise.reject(missingCli),
		});

		await expect(startManagedAgentFirstSession(neverStarted.id)).rejects.toBe(
			missingCli,
		);
	});

	it.each([
		["a session that was already created", [started]],
		["an Agent that is gone", []],
	])("starts nothing for %s", async (_name, agents) => {
		useStore.setState({ agents });
		await expect(startManagedAgentFirstSession("agent-1")).resolves.toBe(false);
		expect(mocks.begin).not.toHaveBeenCalled();
	});
});

describe("an SSH Agent whose session ended before a conversation", () => {
	const exited = new HmuxStructuredTerminalAttachError({
		code: "hmux_session_exited",
		message: "remote_hmux_session_exited",
		retryDirective: "never",
	});
	const ended = agentWith({
		...sshBinding,
		stopFence: stopFenceFixture(),
		credentialId: "acct-work",
		credentialProfileDirectory: ".dure/accounts/acct-work",
	});

	beforeEach(() => {
		mocks.begin.mockReset();
		mocks.resolveRemoteSession.mockReset();
		useStore.setState({ agents: [ended] });
	});

	it("starts a session of its own, on the same Host, folder and account, each time", async () => {
		mocks.resolveRemoteSession.mockRejectedValue(exited);
		mocks.begin.mockReturnValue({ source: "ssh", receipt: Promise.resolve() });
		const seen = new Set<string>(["agent-1"]);
		for (let press = 0; press < 2; press++) {
			await startEndedRemoteAgent(ended.id, "agent:agent-1");
			const [agent] = useStore.getState().agents;
			const binding = agent.runtimeBinding;
			if (binding?.runtime !== "hmux_managed_v1" || binding.source !== "ssh")
				throw new Error("binding changed its kind");
			expect(seen).not.toContain(binding.sessionId);
			seen.add(binding.sessionId);
			expect(agent.sessionId).toBe(binding.sessionId);
			expect(agent.worktreePath).toBe(ended.worktreePath);
			expect(binding).toEqual({
				...sshBinding,
				credentialId: "acct-work",
				credentialProfileDirectory: ".dure/accounts/acct-work",
				sessionId: binding.sessionId,
				createIdempotencyKey: binding.sessionId,
				commandBridgeNonce: `bridge_${binding.sessionId}`,
			});
			expect(mocks.begin).toHaveBeenLastCalledWith(agent, {
				columns: 120,
				rows: 30,
			});
			// That session starts, and ends too.
			useStore.setState({
				agents: [
					{
						...agent,
						runtimeBinding: { ...binding, stopFence: stopFenceFixture() },
					},
				],
			});
		}
		expect(mocks.begin).toHaveBeenCalledTimes(2);
	});

	describe("whose Host process is gone", () => {
		const target = { hostId: "host-1" };
		const listed = (over: object = {}) => ({
			target,
			session: { ...stopFenceFixture(), hostLiveness: "absent", ...over },
		});
		beforeEach(() => {
			mocks.recordEnd.mockReset().mockResolvedValue(undefined);
			mocks.begin.mockReturnValue({ source: "ssh", receipt: Promise.resolve() });
		});

		it.each([
			["a conversation", "conversation-1"],
			["no conversation", undefined],
		])("starts again once the Host recorded the end of one with %s", async (_name, conversationId) => {
			const agent = { ...ended, conversationId };
			useStore.setState({ agents: [agent] });
			mocks.resolveRemoteSession.mockResolvedValue(listed());
			await startEndedRemoteAgent(agent.id, "agent:agent-1", conversationId);
			expect(mocks.recordEnd).toHaveBeenCalledExactlyOnceWith(
				agent.runtimeBinding,
				target,
				stopFenceFixture(),
				{ providerId: agent.provider, conversationId: conversationId ?? null },
			);
			expect(mocks.begin).toHaveBeenCalledOnce();
		});

		it.each([
			["its Host process lives", { hostLiveness: "live" }],
			["the Host can't tell", { hostLiveness: "unknown" }],
			["an older Host doesn't say", { hostLiveness: undefined }],
			["another generation runs under its ID", { hostInstanceId: "another" }],
		])("asks for no stop and starts nothing when %s", async (_name, over) => {
			mocks.resolveRemoteSession.mockResolvedValue(listed(over));
			await expect(startEndedRemoteAgent(ended.id, "agent:agent-1")).rejects.toThrow(
				"managed_exited_conversation_recovery_required",
			);
			expect(mocks.recordEnd).not.toHaveBeenCalled();
			expect(mocks.begin).not.toHaveBeenCalled();
			expect(useStore.getState().agents).toEqual([ended]);
		});

		it.each([
			[
				"that it can't confirm the end",
				"hmux_remote_managed_stop_outcome_unknown: provider still live",
				/^managed_exited_conversation_recovery_required$/,
			],
			["any other refusal", "hmux_remote_managed_stop_refused: unsupported schema", /unsupported schema/],
		])("starts nothing and says %s", async (_name, refusal, reason) => {
			mocks.resolveRemoteSession.mockResolvedValue(listed());
			mocks.recordEnd.mockImplementation(async () => {
				throw new Error(refusal);
			});
			await expect(startEndedRemoteAgent(ended.id, "agent:agent-1")).rejects.toThrow(
				reason,
			);
			expect(mocks.begin).not.toHaveBeenCalled();
			expect(useStore.getState().agents).toEqual([ended]);
		});
	});

	it("resumes the conversation it is given in the new session, and keeps it for the next try", async () => {
		mocks.resolveRemoteSession.mockRejectedValue(exited);
		mocks.begin.mockImplementation(createFails(new Error("ssh: timed out")));
		await expect(
			startEndedRemoteAgent(ended.id, "agent:agent-1", "conversation-1"),
		).rejects.toThrow("timed out");
		const [agent] = useStore.getState().agents;
		expect(agent).toMatchObject({
			conversationId: "conversation-1",
			worktreePath: ended.worktreePath,
		});
		expect(agent.sessionId).not.toBe(ended.sessionId);
		expect(mocks.begin.mock.calls[0][0]).toBe(agent);
		expect(managedAgentAwaitsFirstStart(agent)).toBe(true);
	});

	describe("whose create the Host closed", () => {
		// A refused native command throws its text, not an Error.
		const closed =
			"session_checkout_failed: session_checkout_closing: checkout claim admission is closed";
		const fork = {
			...agentWith(sshBinding),
			pendingCmd: "claude --resume source --fork-session",
			forkedFromConversationId: "source",
		};
		const press = async () => {
			useStore.setState({ agents: [fork] });
			mocks.begin
				.mockReset()
				.mockImplementationOnce(createFails(closed))
				.mockReturnValueOnce({ source: "ssh", receipt: Promise.resolve() });
			await startManagedAgentFirstSession(fork.id);
			return mocks.begin.mock.calls[1]?.[0] as Agent;
		};

		it("starts another session once the old one is stopped, and keeps a fork's command", async () => {
			mocks.stop.mockReset().mockImplementation(async () => {
				expect(mocks.begin).toHaveBeenCalledTimes(1);
			});
			const second = await press();
			expect(mocks.stop).toHaveBeenCalledExactlyOnceWith(fork);
			expect(second.sessionId).toMatch(/^session_[0-9a-f]{32}$/);
			expect(second.runtimeBinding).toMatchObject({
				sessionId: second.sessionId,
				createIdempotencyKey: second.sessionId,
			});
			expect(second).toMatchObject({
				pendingCmd: fork.pendingCmd,
				forkedFromConversationId: "source",
				worktreePath: fork.worktreePath,
			});
			// Another window's press names the same session.
			expect((await press()).sessionId).toBe(second.sessionId);
		});

		it("starts another session when the Host never made the old one", async () => {
			mocks.stop
				.mockReset()
				.mockRejectedValue(new ManagedSessionAbsentError("agent-1", "project-1"));
			expect((await press()).sessionId).not.toBe(fork.sessionId);
		});

		it("counts a start that another press finished meanwhile", async () => {
			mocks.stop.mockReset().mockImplementation(async () => {
				useStore.setState({
					agents: [
						{
							...fork,
							sessionId: "session-2",
							runtimeBinding: {
								...sshBinding,
								sessionId: "session-2",
								stopFence: stopFenceFixture(),
							},
						},
					],
				});
			});
			await expect(press()).resolves.toBeUndefined();
			expect(mocks.begin).toHaveBeenCalledTimes(1);
		});

		it("starts nothing while the old one may still run", async () => {
			mocks.stop.mockReset().mockRejectedValue(new Error("stop_pending"));
			await expect(press()).rejects.toThrow("stop_pending");
			expect(mocks.begin).toHaveBeenCalledTimes(1);
			expect(useStore.getState().agents).toEqual([fork]);
		});
	});

	it("keeps the create of a session a backend placed, closed or not", async () => {
		const placed = agentWith({ ...sshBinding, backendProfileId: "profile-1" });
		useStore.setState({ agents: [placed] });
		mocks.begin.mockImplementation(
			createFails(new Error("session_checkout_closing: closed")),
		);
		await expect(startManagedAgentFirstSession(placed.id)).rejects.toThrow("closing");
		expect(useStore.getState().agents).toEqual([placed]);
	});

	it("shows the newest failure in the pane, and none once the start works", async () => {
		mocks.resolveRemoteSession.mockRejectedValue(exited);
		const health = () => getHmuxPaneHealth(hmuxPaneHealthId("desktop-1", "agent:agent-1"));
		const refuse = (message: string) =>
			mocks.begin.mockImplementation(createFails(new Error(message)));
		refuse("no CLI");
		await expect(startEndedRemoteAgent(ended.id, "agent:agent-1", "conversation-1")).rejects.toThrow("no CLI");
		refuse("no credential");
		await expect(startAgentFirstSessionInPane(ended.id, "agent:agent-1")).rejects.toThrow("no credential");
		expect(health()).toMatchObject({ state: "error", reason: "no credential" });
		mocks.begin.mockReturnValue({ source: "ssh", receipt: Promise.resolve() });
		await expect(startAgentFirstSessionInPane(ended.id, "agent:agent-1")).resolves.toBe(true);
		expect(health()).toBeUndefined();
	});

	it("starts an Agent that has no pane here", async () => {
		mocks.resolveRemoteSession.mockRejectedValue(exited);
		mocks.resolvePane.mockRejectedValueOnce(new Error("pane_not_found"));
		mocks.begin.mockReturnValue({ source: "ssh", receipt: Promise.resolve() });
		await startEndedRemoteAgent(ended.id, "agent:agent-1", "conversation-1");
		expect(mocks.begin).toHaveBeenCalledOnce();
	});

	it("starts one session for two presses", async () => {
		mocks.resolveRemoteSession.mockRejectedValue(exited);
		mocks.begin.mockReturnValue({ source: "ssh", receipt: Promise.resolve() });
		await Promise.all([
			startEndedRemoteAgent(ended.id, "agent:agent-1"),
			startEndedRemoteAgent(ended.id, "agent:agent-1"),
		]);
		const sessions = mocks.begin.mock.calls.map(([agent]) => agent.sessionId);
		expect(new Set(sessions).size).toBe(1);
	});

	it.each([
		[
			"the Host says it still runs",
			() => Promise.resolve({ session: { hostLiveness: "live" } }),
			"managed_exited_conversation_recovery_required",
		],
		[
			"the Host can't be reached",
			() => Promise.reject(new Error("ssh: timed out")),
			"ssh: timed out",
		],
		[
			"the Host's listing leaves it out",
			() => Promise.reject(new Error("remote_hmux_session_not_found")),
			"remote_hmux_session_not_found",
		],
	])("keeps the session when %s", async (_name, answer, reason) => {
		mocks.resolveRemoteSession.mockImplementation(answer);
		await expect(startEndedRemoteAgent(ended.id, "agent:agent-1")).rejects.toThrow(
			reason,
		);
		expect(mocks.begin).not.toHaveBeenCalled();
		expect(useStore.getState().agents).toEqual([ended]);
	});

	it("leaves a start that failed to be tried again", async () => {
		mocks.resolveRemoteSession.mockRejectedValue(exited);
		mocks.begin.mockImplementation(
			createFails(new Error("claude is not installed on the Host")),
		);
		await expect(startEndedRemoteAgent(ended.id, "agent:agent-1")).rejects.toThrow(
			"not installed",
		);
		expect(managedAgentAwaitsFirstStart(useStore.getState().agents[0])).toBe(
			true,
		);
		expect(
			getHmuxPaneHealth(hmuxPaneHealthId("desktop-1", "agent:agent-1")),
		).toMatchObject({
			state: "error",
			reason: "claude is not installed on the Host",
		});
	});

	it.each([
		["one only this app keeps", true, ended],
		[
			"one a backend placed",
			false,
			agentWith({ ...sshBinding, backendProfileId: "profile-1" }),
		],
		["one with a conversation", false, { ...ended, conversationId: "c-1" }],
		["a local one", false, agentWith(managedBindingFixture())],
	])("starts fresh here: %s, %s", (_name, here, agent) => {
		expect(remoteAgentStartsFreshHere(agent)).toBe(here);
	});
});

describe("Resume from the Spaces list", () => {
	beforeEach(() => {
		mocks.begin.mockReset();
		mocks.openAgentPanel.mockReset();
		useStore.setState({ agents: [] });
	});

	it("opens the pane and starts a session that was never created, the pane showing it as brought back", async () => {
		useStore.setState({ agents: [neverStarted] });
		mocks.openAgentPanel.mockReturnValue("agent:agent-1");
		let commit!: () => void;
		mocks.begin.mockReturnValue({
			source: "ssh",
			receipt: new Promise<void>((resolve) => {
				commit = resolve;
			}),
		});
		const health = hmuxPaneHealthId("desktop-1", "agent:agent-1");

		const resumed = resumeAgentPanel("desktop-1", neverStarted);
		expect(mocks.openAgentPanel).toHaveBeenCalledExactlyOnceWith(
			"desktop-1",
			neverStarted,
		);
		await vi.waitFor(() => expect(mocks.begin).toHaveBeenCalledOnce());
		expect(getHmuxPaneHealth(health)).toMatchObject({
			state: "recovering",
			reason: "first_start",
		});

		commit();
		await resumed;
		expect(getHmuxPaneHealth(health)?.state).not.toBe("recovering");
	});

	it("leaves a failed start's cause on the pane", async () => {
		useStore.setState({ agents: [neverStarted] });
		mocks.openAgentPanel.mockReturnValue("agent:agent-1");
		mocks.begin.mockReturnValue({
			source: "ssh",
			receipt: Promise.reject(
				new Error("Claude Code isn't installed on Build box"),
			),
		});

		await resumeAgentPanel("desktop-2", neverStarted);

		expect(
			getHmuxPaneHealth(hmuxPaneHealthId("desktop-2", "agent:agent-1")),
		).toMatchObject({
			state: "error",
			reason: "Claude Code isn't installed on Build box",
		});
	});

	it("opens Host sign-in when Resume from Spaces fails with remote_credential_unavailable", async () => {
		const host = {
			id: "host-1",
			name: "Build box",
			host: "build.example",
			port: 22,
			user: "dev",
			auth: "key" as const,
		};
		const account = {
			id: "acct-work",
			name: "Work",
			provider: "claude" as const,
			dir: "/tmp/acct-work",
		};
		const project = {
			id: "proj-ssh",
			name: "Repo",
			path: "/srv/repo",
			isRepo: true,
			kind: "ssh" as const,
			sshHostId: host.id,
		};
		const agentNeedingSignIn = agentFixture({
			id: "agent-1",
			projectId: project.id,
			provider: "claude",
			sessionId: "agent-1",
			sessionKind: "ssh",
			worktreePath: "/srv/repo/.worktrees/agent-1",
			credentialId: account.id,
			runtimeBinding: sshBinding,
		});
		const dockview = { id: "dock-1" };
		useStore.setState({
			agents: [agentNeedingSignIn],
			projects: [project],
			sshHosts: [host],
			accounts: [account],
		});
		mocks.openAgentPanel.mockReturnValue("agent:agent-1");
		mocks.getDockview.mockReturnValue(dockview);
		mocks.prepareRemoteAccountLogin.mockResolvedValue("claude login");
		mocks.openTerminal.mockResolvedValue(undefined);
		mocks.begin.mockReturnValue({
			source: "ssh",
			receipt: Promise.reject(
				new Error("remote_credential_unavailable: no login on Host"),
			),
		});

		await resumeAgentPanel("desktop-signin", agentNeedingSignIn);

		expect(mocks.prepareRemoteAccountLogin).toHaveBeenCalledExactlyOnceWith(
			host,
			agentNeedingSignIn.worktreePath,
			account,
		);
		expect(mocks.openTerminal).toHaveBeenCalledExactlyOnceWith(dockview, {
			kind: "ssh",
			hostId: host.id,
			hostName: host.name,
			commandLine: "claude login",
			title: expect.stringContaining(account.name),
		});
		expect(
			getHmuxPaneHealth(hmuxPaneHealthId("desktop-signin", "agent:agent-1")),
		).toMatchObject({
			state: "error",
			reason: "remote_credential_unavailable: no login on Host",
		});
	});

	it.each([
		["a session that was already created", started, "agent:agent-1"],
		["a pane that did not open", neverStarted, false],
	])("only opens the pane for %s", async (_name, agent, opened) => {
		useStore.setState({ agents: [agent] });
		mocks.openAgentPanel.mockReturnValue(opened);

		await resumeAgentPanel("desktop-3", agent);

		expect(mocks.openAgentPanel).toHaveBeenCalledOnce();
		expect(mocks.begin).not.toHaveBeenCalled();
	});
});
