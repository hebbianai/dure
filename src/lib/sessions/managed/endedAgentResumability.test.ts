import { describe, expect, it } from "vitest";
import { canResumeEndedAgent } from "@/lib/sessions/managed/endedAgentResumability";
import {
	agentFixture,
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";

const projects = [{ id: "project-1" }];

describe("canResumeEndedAgent", () => {
	it("allows local managed agents with a recorded conversation, checkout, and existing project", () => {
		const resumable = managedAgentFixture({
			conversationId: "conv-1",
			worktreePath: "/repo/.worktrees/agent-1",
		});
		expect(canResumeEndedAgent(resumable, projects)).toBe(true);

		const projected = managedAgentFixture({
			runtimeBinding: managedBindingFixture({
				conversationIdentity: {
					...stopFenceFixture(),
					schemaVersion: 1,
					sessionId: "session-1",
					workspaceId: "workspace-1",
					revision: "1",
					observedThroughOutputSeq: "1",
					source: "provider_event",
					providerId: "codex",
					conversationId: "conv-projected",
				},
			}),
		});
		expect(canResumeEndedAgent(projected, projects)).toBe(true);
	});

	it("rejects managed agents whose conversation, checkout, or project is missing", () => {
		expect(
			canResumeEndedAgent(
				managedAgentFixture({
					runtimeBinding: managedBindingFixture({
						stopFence: stopFenceFixture(),
					}),
				}),
				projects,
			),
		).toBe(false);
		expect(
			canResumeEndedAgent(
				managedAgentFixture({ conversationId: "conv-1", worktreePath: "   " }),
				projects,
			),
		).toBe(false);
		expect(
			canResumeEndedAgent(
				managedAgentFixture({ conversationId: "conv-1", projectId: "gone" }),
				projects,
			),
		).toBe(false);
	});

	it("allows a local managed agent whose session was never created, while its project exists", () => {
		const neverCreated = managedAgentFixture();
		expect(canResumeEndedAgent(neverCreated, projects)).toBe(true);
		expect(
			canResumeEndedAgent({ ...neverCreated, projectId: "gone" }, projects),
		).toBe(false);
	});

	it("rejects legacy non-managed bindings and an SSH agent a backend placed, and allows other SSH agents with a conversation or awaiting first start", () => {
		expect(
			canResumeEndedAgent(agentFixture({ conversationId: "conv-1" }), projects),
		).toBe(false);
		const sshBinding = {
			schemaVersion: 1 as const,
			runtime: "hmux_managed_v1" as const,
			source: "ssh" as const,
			hostId: "build-box",
			sessionId: "session-1",
			workspaceId: "workspace-1",
			createIdempotencyKey: "create-1",
			commandBridgeNonce: "nonce-1",
		};
		expect(
			canResumeEndedAgent(
				agentFixture({
					conversationId: "conv-1",
					sessionKind: "ssh",
					runtimeBinding: { ...sshBinding, stopFence: stopFenceFixture() },
				}),
				projects,
			),
		).toBe(true);
		expect(
			canResumeEndedAgent(
				agentFixture({
					conversationId: "conv-1",
					sessionKind: "ssh",
					runtimeBinding: {
						...sshBinding,
						backendProfileId: "profile-1",
						stopFence: stopFenceFixture(),
					},
				}),
				projects,
			),
		).toBe(false);
		expect(
			canResumeEndedAgent(
				agentFixture({
					sessionKind: "ssh",
					runtimeBinding: sshBinding,
				}),
				projects,
			),
		).toBe(true);
	});

	it("allows Chat agents while their project still exists and rejects them once it is gone", () => {
		const chat = agentFixture({
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "local",
				interactionSessionId: "interaction-1",
			},
		});
		expect(canResumeEndedAgent(chat, projects)).toBe(true);
		expect(canResumeEndedAgent({ ...chat, projectId: "gone" }, projects)).toBe(
			false,
		);
	});
});
