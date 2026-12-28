import { describe, expect, it } from "vitest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { remoteHmuxManagedBinding } from "@/lib/terminal/terminalBinding";
import { answersOnlyInTerminal } from "@/lib/work/agentInWork";
import {
	isWorkAttentionState,
	resolveWorkAttentionRoute,
	resolveWorkSideWorkSurface,
	workViewAfterSwitchToTerminal,
} from "@/lib/work/workSideWorkView";
import {
	agentFixture,
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import type { Agent, AgentRuntimeBindingV1 } from "@/types";

const EPOCH = "epoch-1";

const runningRuntime: HmuxAgentRuntimeState = {
	terminalEpoch: EPOCH,
	revision: "2",
	observedThroughOutputSeq: "10",
	source: "provider_event",
	lifecycle: "running",
	activity: "working",
	attention: "none",
	turnCompletedCount: "1",
};

const conversationIdentity = {
	...stopFenceFixture({ terminalEpoch: EPOCH }),
	schemaVersion: 1 as const,
	sessionId: "sess-1",
	workspaceId: "ws-1",
	revision: "2",
	observedThroughOutputSeq: "10",
	source: "provider_event" as const,
	providerId: "claude" as const,
	conversationId: "conv-1",
};

function localManagedAgent(patch: Partial<Agent> = {}): Agent {
	return managedAgentFixture({
		id: "agent-1",
		provider: "claude",
		sessionId: "sess-1",
		sessionKind: "pty",
		conversationId: "conv-1",
		runtimeBinding: managedBindingFixture({
			sessionId: "sess-1",
			workspaceId: "ws-1",
			conversationIdentity,
		}),
		...patch,
	});
}

function structuredChatAgent(patch: Partial<Agent> = {}): Agent {
	return agentFixture({
		id: "agent-chat",
		provider: "claude",
		sessionId: "sess-chat",
		runtimeBinding: undefined,
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: "interaction-1",
		},
		...patch,
	});
}

function sshManagedAgent(patch: Partial<Agent> = {}): Agent {
	const sshBinding: Extract<
		AgentRuntimeBindingV1,
		{ runtime: "hmux_managed_v1"; source: "ssh" }
	> = {
		schemaVersion: 1,
		runtime: "hmux_managed_v1",
		source: "ssh",
		hostId: "ssh-dev",
		backendProfileId: "ssh-dev",
		sessionId: "sess-ssh",
		workspaceId: "ws-ssh",
		createIdempotencyKey: "create-ssh-1",
		commandBridgeNonce: "nonce-ssh-1",
	};
	return agentFixture({
		id: "agent-ssh",
		provider: "codex",
		sessionId: "sess-ssh",
		sessionKind: "ssh",
		runtimeBinding: sshBinding,
		...patch,
	});
}

describe("resolveWorkSideWorkSurface", () => {
	it("offers Chat → Terminal switch and large window for structured chat agents", () => {
		const surface = resolveWorkSideWorkSurface({
			agent: structuredChatAgent(),
			runtime: undefined,
			state: "waiting",
			observed: true,
			workView: undefined,
		});
		expect(surface).toMatchObject({
			kind: "chat",
			canOpenLargeWindow: true,
			canSwitchToTerminal: true,
			showsTerminal: false,
		});
	});

	it("defaults a running local managed native agent to Conversation while offering Terminal and Chat", () => {
		const surface = resolveWorkSideWorkSurface({
			agent: localManagedAgent({ nativeView: undefined }),
			runtime: runningRuntime,
			state: "working",
			observed: true,
			workView: undefined,
		});
		expect(surface).toMatchObject({
			kind: "terminal",
			canOpenLargeWindow: true,
			presentedView: "conversation",
			conversationOffered: true,
			conversationAvailable: true,
			chatAvailable: true,
			canSwitchView: true,
			showsTerminal: false,
			forceTerminal: false,
		});
	});

	it("switches a running local managed native agent to terminal in place when Work selects terminal", () => {
		const surface = resolveWorkSideWorkSurface({
			agent: localManagedAgent({ nativeView: undefined }),
			runtime: runningRuntime,
			state: "working",
			observed: true,
			workView: workViewAfterSwitchToTerminal(),
		});
		expect(surface).toMatchObject({
			kind: "terminal",
			presentedView: "terminal",
			conversationOffered: true,
			conversationAvailable: true,
			chatAvailable: true,
			canSwitchView: true,
			showsTerminal: true,
			forceTerminal: true,
		});
	});

	it("respects an explicit Conversation choice in Work even if agent.nativeView was terminal", () => {
		const surface = resolveWorkSideWorkSurface({
			agent: localManagedAgent({ nativeView: "terminal" }),
			runtime: runningRuntime,
			state: "waiting",
			observed: true,
			workView: "conversation",
		});
		expect(surface).toMatchObject({
			kind: "terminal",
			presentedView: "conversation",
			showsTerminal: false,
			forceTerminal: false,
		});
	});

	it("respects an explicit agent.nativeView === 'terminal' when Work has no local override", () => {
		const surface = resolveWorkSideWorkSurface({
			agent: localManagedAgent({ nativeView: "terminal" }),
			runtime: runningRuntime,
			state: "waiting",
			observed: true,
			workView: undefined,
		});
		expect(surface).toMatchObject({
			kind: "terminal",
			presentedView: "terminal",
			showsTerminal: true,
			forceTerminal: true,
		});
	});

	it("keeps an exited local managed agent on its ended conversation rather than forcing a dead terminal", () => {
		const surface = resolveWorkSideWorkSurface({
			agent: localManagedAgent({ nativeView: "terminal" }),
			runtime: { ...runningRuntime, lifecycle: "exited", activity: "waiting" },
			state: "exited",
			observed: true,
			workView: "terminal",
		});
		expect(surface).toMatchObject({
			kind: "terminal",
			presentedView: "terminal",
			conversationOffered: true,
			conversationAvailable: false,
			showsTerminal: false,
			forceTerminal: false,
		});
	});

	it("offers Terminal, Conversation, and Chat for local managed Pi agents", () => {
		const pi = localManagedAgent({
			provider: "pi",
			runtimeBinding: managedBindingFixture({
				sessionId: "sess-1",
				workspaceId: "ws-1",
				conversationIdentity: { ...conversationIdentity, providerId: "pi" },
			}),
		});
		const surface = resolveWorkSideWorkSurface({
			agent: pi,
			runtime: runningRuntime,
			state: "waiting",
			observed: true,
			workView: undefined,
		});
		expect(surface).toMatchObject({
			kind: "terminal",
			presentedView: "conversation",
			conversationOffered: true,
			conversationAvailable: true,
			chatAvailable: true,
			canSwitchView: true,
			showsTerminal: false,
		});
	});

	it("offers Terminal ↔ Chat (without Conversation) for SSH managed Claude/Codex agents", () => {
		const surface = resolveWorkSideWorkSurface({
			agent: sshManagedAgent(),
			runtime: undefined,
			state: "waiting",
			observed: true,
			workView: undefined,
		});
		expect(surface).toMatchObject({
			kind: "terminal",
			presentedView: "terminal",
			conversationOffered: false,
			conversationAvailable: false,
			chatAvailable: true,
			canSwitchView: true,
			showsTerminal: true,
		});
	});

	it("offers Conversation but keeps the terminal until Antigravity records its identity", () => {
		const agy = localManagedAgent({
			provider: "antigravity",
			conversationId: undefined,
			runtimeBinding: managedBindingFixture({ sessionId: "sess-1" }),
		});
		const surface = resolveWorkSideWorkSurface({
			agent: agy,
			runtime: runningRuntime,
			state: "working",
			observed: true,
			workView: undefined,
		});
		expect(surface).toMatchObject({
			kind: "terminal",
			canOpenLargeWindow: true,
			presentedView: "terminal",
			conversationOffered: true,
			conversationAvailable: false,
			chatAvailable: true,
			canSwitchView: true,
			showsTerminal: true,
		});
	});

	it("omits the view switch for terminal-only providers while keeping Open in a large window", () => {
		const kimi = localManagedAgent({
			provider: "kimi",
			conversationId: undefined,
			runtimeBinding: managedBindingFixture({ sessionId: "sess-1" }),
		});
		const surface = resolveWorkSideWorkSurface({
			agent: kimi,
			runtime: runningRuntime,
			state: "working",
			observed: true,
			workView: undefined,
		});
		expect(surface).toMatchObject({
			kind: "terminal",
			canOpenLargeWindow: true,
			conversationOffered: false,
			chatAvailable: false,
			canSwitchView: false,
			showsTerminal: true,
		});
	});

	it("returns unavailable when the agent has no valid session window target", () => {
		const unbound = agentFixture({
			id: "agent-unbound",
			runtimeBinding: undefined,
			interactionProfile: undefined,
		});
		const surface = resolveWorkSideWorkSurface({
			agent: unbound,
			runtime: undefined,
			state: "waiting",
			observed: true,
			workView: undefined,
		});
		expect(surface).toEqual({
			kind: "unavailable",
			canOpenLargeWindow: false,
			showsTerminal: false,
			forceTerminal: false,
		});
	});
});

describe("resolveWorkAttentionRoute", () => {
	it("identifies approval, input, and sign-in as the exact attention marks", () => {
		expect(isWorkAttentionState("blocked")).toBe(true);
		expect(isWorkAttentionState("input")).toBe(true);
		expect(isWorkAttentionState("signedOut")).toBe(true);
		for (const other of [
			"working",
			"waiting",
			"error",
			"connecting",
			"exited",
			"unknown",
		] as const) {
			expect(isWorkAttentionState(other)).toBe(false);
		}
	});

	it("routes answerable native approvals and questions to the top-of-side-panel card", () => {
		const agent = localManagedAgent();
		const approvalRuntime: HmuxAgentRuntimeState = {
			...runningRuntime,
			activity: "waiting",
			attention: "approval_required",
			attentionId: "att-approve-1",
			approvalRequest: {
				toolName: "Bash",
				summary: "pnpm db:migrate",
				choices: ["approve", "deny"],
				dialogName: "approve Bash",
			},
		};
		expect(
			resolveWorkAttentionRoute({
				agent,
				runtime: approvalRuntime,
				display: "blocked",
			}),
		).toEqual({ kind: "work_card" });

		const server = sshManagedAgent({ provider: "claude" });
		const direct = sshManagedAgent({
			provider: "claude",
			runtimeBinding: remoteHmuxManagedBinding("sess-ssh", "ws-ssh", "ssh-dev", "nonce-ssh-1"),
		});
		for (const target of [server, direct]) {
			expect(answersOnlyInTerminal(target, approvalRuntime)).toBe(target === direct);
			expect(
				resolveWorkAttentionRoute({
					agent: target,
					runtime: approvalRuntime,
					display: "blocked",
				}),
			).toEqual({ kind: target === direct ? "terminal" : "work_card" });
		}

		const questionRuntime: HmuxAgentRuntimeState = {
			...runningRuntime,
			activity: "waiting",
			attention: "input_required",
			attentionId: "att-question-1",
			questionRequest: {
				questions: [
					{
						question: "Which target?",
						options: [{ label: "Staging" }, { label: "Production" }],
					},
				],
				dialogName: "question: Which target?",
			},
		};
		expect(
			resolveWorkAttentionRoute({
				agent,
				runtime: questionRuntime,
				display: "input",
			}),
		).toEqual({ kind: "work_card" });
	});

	it("routes terminal-only approvals, unreported dialogs, and free-text questions straight to in-place terminal", () => {
		const agent = localManagedAgent();

		// Approval whose choices are empty (terminal-only).
		expect(
			resolveWorkAttentionRoute({
				agent,
				runtime: {
					...runningRuntime,
					activity: "waiting",
					attention: "approval_required",
					attentionId: "att-term-1",
					approvalRequest: {
						toolName: "Bash",
						summary: "rm -rf /tmp/x",
						choices: [],
					},
				},
				display: "blocked",
			}),
		).toEqual({ kind: "terminal" });

		// Approval reported without structured card details (e.g. generic TUI prompt).
		expect(
			resolveWorkAttentionRoute({
				agent,
				runtime: {
					...runningRuntime,
					activity: "waiting",
					attention: "approval_required",
					attentionId: "att-raw-1",
				},
				display: "blocked",
			}),
		).toEqual({ kind: "terminal" });

		// Question without dialogName / free-text trust prompt.
		expect(
			resolveWorkAttentionRoute({
				agent,
				runtime: {
					...runningRuntime,
					activity: "waiting",
					attention: "input_required",
					attentionId: "att-trust-1",
					questionRequest: {
						questions: [{ question: "Trust this folder?", options: [] }],
					},
				},
				display: "input",
			}),
		).toEqual({ kind: "terminal" });
	});

	it("leads from a failed turn to the agent's terminal, or a Chat agent's work (#4284)", () => {
		const route = (agent: Agent, lifecycle: "running" | "exited" = "running") =>
			resolveWorkAttentionRoute({ agent, runtime: { ...runningRuntime, lifecycle }, display: "error" });
		expect(route(localManagedAgent())).toEqual({ kind: "terminal" });
		expect(route(localManagedAgent(), "exited")).toEqual({ kind: "none" });
		expect(route(structuredChatAgent())).toEqual({ kind: "show_work" });
	});

	it("routes sign-in to in-place terminal for a live terminal agent, and to the agent pane for Chat or exited agents", () => {
		const terminalAgent = localManagedAgent();
		expect(
			resolveWorkAttentionRoute({
				agent: terminalAgent,
				runtime: {
					...runningRuntime,
					activity: "waiting",
					attention: "error",
				},
				display: "signedOut",
			}),
		).toEqual({ kind: "terminal" });

		expect(
			resolveWorkAttentionRoute({
				agent: terminalAgent,
				runtime: { ...runningRuntime, lifecycle: "exited", activity: "waiting" },
				display: "signedOut",
			}),
		).toEqual({ kind: "reveal_pane" });

		expect(
			resolveWorkAttentionRoute({
				agent: structuredChatAgent(),
				runtime: undefined,
				display: "signedOut",
			}),
		).toEqual({ kind: "reveal_pane" });
	});

	it("routes structured Chat approvals and questions to the top card when pending requests exist, else to the pane", () => {
		const chatAgent = structuredChatAgent();
		expect(
			resolveWorkAttentionRoute({
				agent: chatAgent,
				runtime: undefined,
				display: "blocked",
				pendingChatRequestCount: 1,
			}),
		).toEqual({ kind: "work_card" });
		expect(
			resolveWorkAttentionRoute({
				agent: chatAgent,
				runtime: undefined,
				display: "input",
			}),
		).toEqual({ kind: "work_card" });
		expect(
			resolveWorkAttentionRoute({
				agent: chatAgent,
				runtime: undefined,
				display: "blocked",
				pendingChatRequestCount: 0,
			}),
		).toEqual({ kind: "reveal_pane" });
	});

	it("routes a usage-limit stop like a failed turn, not a pending request card (#4724)", () => {
		expect(
			resolveWorkAttentionRoute({
				agent: structuredChatAgent(),
				runtime: undefined,
				display: "limit",
			}),
		).toEqual({ kind: "show_work" });
		expect(
			resolveWorkAttentionRoute({
				agent: localManagedAgent(),
				runtime: runningRuntime,
				display: "limit",
			}),
		).toEqual({ kind: "terminal" });
	});

	it("returns none for non-attention states, missing/unbound agents, or exited unanswerable native waits", () => {
		const agent = localManagedAgent();
		expect(
			resolveWorkAttentionRoute({
				agent,
				runtime: runningRuntime,
				display: "working",
			}),
		).toEqual({ kind: "none" });
		expect(
			resolveWorkAttentionRoute({
				agent: undefined,
				runtime: undefined,
				display: "blocked",
			}),
		).toEqual({ kind: "none" });
		expect(
			resolveWorkAttentionRoute({
				agent: agentFixture({ id: "unbound", runtimeBinding: undefined }),
				runtime: undefined,
				display: "blocked",
			}),
		).toEqual({ kind: "none" });
		expect(
			resolveWorkAttentionRoute({
				agent,
				runtime: { ...runningRuntime, lifecycle: "exited", activity: "waiting" },
				display: "blocked",
			}),
		).toEqual({ kind: "none" });
	});
});
