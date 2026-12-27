import { describe, expect, it } from "vitest";
import { nativeConversationRecord } from "@/lib/agents/nativeConversationView";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import {
	managedAgentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import type { Agent } from "@/types";

const identity = {
	...stopFenceFixture({ terminalEpoch: "epoch-1" }),
	schemaVersion: 1 as const,
	sessionId: "session-1",
	workspaceId: "workspace-1",
	revision: "1",
	observedThroughOutputSeq: "1",
	source: "provider_event" as const,
	providerId: "codex" as const,
	conversationId: "conversation-1",
};

const recorded = managedAgentFixture({
	runtimeBinding: managedBindingFixture({ conversationIdentity: identity }),
});

const running: HmuxAgentRuntimeState = {
	terminalEpoch: "epoch-1",
	revision: "1",
	observedThroughOutputSeq: "1",
	source: "provider_event",
	lifecycle: "running",
	activity: "waiting",
	attention: "none",
	turnCompletedCount: "3",
};

const source = (conversationId: string) => ({
	kind: "local",
	agentId: "agent-1",
	provider: "codex",
	conversationId,
});

describe("nativeConversationRecord", () => {
	it("is the live conversation, with its runtime, while the pane could show it", () => {
		expect(nativeConversationRecord(recorded, running, "working")).toEqual({
			kind: "live",
			source: source("conversation-1"),
			runtime: running,
			terminalEpoch: "epoch-1",
			working: true,
		});
		// After an Escape interrupt, the Host keeps activity at working while
		// the program reports itself at rest; the conversation ends its live
		// responding indicator without changing agent activity (#1727).
		expect(
			nativeConversationRecord(
				recorded,
				{ ...running, activity: "working", programStatus: { state: "idle" } },
				"working",
			),
		).toMatchObject({ kind: "live", working: false });
		expect(
			nativeConversationRecord(
				recorded,
				{ ...running, activity: "working", programStatus: { state: "working" } },
				"working",
			),
		).toMatchObject({ kind: "live", working: true });
		// A pane that cannot show it now has none, as its View menu says.
		expect(
			nativeConversationRecord(recorded, running, "working", true),
		).toBe(undefined);
	});

	it("is the last recorded conversation, read only, once the session has ended", () => {
		const ended = {
			kind: "ended",
			source: source("conversation-1"),
			terminalEpoch: "epoch-1",
		};
		// Gone from the Host, or still there as an exited generation.
		expect(nativeConversationRecord(recorded, undefined, "exited")).toEqual(
			ended,
		);
		expect(
			nativeConversationRecord(
				recorded,
				{ ...running, lifecycle: "exited" },
				"exited",
			),
		).toEqual(ended);
	});

	it("is nothing while the session's state is unknown or not yet this conversation's", () => {
		expect(nativeConversationRecord(recorded, undefined, "unknown")).toBe(
			undefined,
		);
		expect(
			nativeConversationRecord(
				recorded,
				{ ...running, terminalEpoch: "epoch-2" },
				"waiting",
			),
		).toBe(undefined);
	});

	it("reads an ended Agent's own recorded id only when its binding records none", () => {
		const unbound = (patch: Partial<Agent>) =>
			managedAgentFixture({ conversationId: "conversation-0", ...patch });
		// Its record names no generation, so it has none.
		expect(nativeConversationRecord(unbound({}), undefined, "exited")).toEqual({
			kind: "ended",
			source: source("conversation-0"),
		});
		// Never for a live session, and never past a record for another
		// provider.
		expect(nativeConversationRecord(unbound({}), running, "waiting")).toBe(
			undefined,
		);
		expect(
			nativeConversationRecord(
				unbound({
					runtimeBinding: managedBindingFixture({
						conversationIdentity: { ...identity, providerId: "claude" },
					}),
				}),
				undefined,
				"exited",
			),
		).toBe(undefined);
	});

	it("shows the recorded Antigravity conversation live and after exit", () => {
		const agent = managedAgentFixture({
			provider: "antigravity",
			runtimeBinding: managedBindingFixture({
				conversationIdentity: { ...identity, providerId: "antigravity" },
			}),
		});
		const expected = { ...source(identity.conversationId), provider: agent.provider };
		expect(nativeConversationRecord(agent, running, "waiting")).toMatchObject({
			kind: "live",
			source: expected,
		});
		expect(nativeConversationRecord(agent, undefined, "exited")).toMatchObject({
			kind: "ended",
			source: expected,
		});
	});

	it("is nothing for a remote, standalone or unsupported terminal", () => {
		const others: Agent[] = [
			{ ...recorded, provider: "opencode" },
			{
				...recorded,
				sessionKind: "ssh",
				runtimeBinding: {
					...identity,
					schemaVersion: 1,
					runtime: "hmux_managed_v1",
					source: "ssh",
					hostId: "host-1",
					createIdempotencyKey: "create-1",
					commandBridgeNonce: "bridge-1",
					conversationIdentity: identity,
				},
			},
			{
				...recorded,
				runtimeBinding: {
					schemaVersion: 1,
					runtime: "hmux_standalone_v1",
					source: "local",
					hostId: "local",
					sessionId: "session-1",
					workspaceId: "workspace-1",
				},
				conversationId: "conversation-1",
			},
		];
		for (const agent of others) {
			expect(nativeConversationRecord(agent, undefined, "exited")).toBe(
				undefined,
			);
		}
	});
});
