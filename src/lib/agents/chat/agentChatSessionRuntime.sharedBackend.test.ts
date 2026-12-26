import { describe, expect, it, vi } from "vitest";
import type { AgentChatSubmission } from "@/lib/agents/chat/agentChatSubmission";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { acquireAgentChatSession } from "./agentChatSessionRuntime";

type Invoke = (
	command: string,
	arguments_: Record<string, unknown>,
) => Promise<unknown>;

const backend = vi.hoisted(() => ({
	invoke: undefined as Invoke | undefined,
	storeChanged: new Set<() => void>(),
}));
// The real conversation client, over a backend the test answers for.
vi.mock("@tauri-apps/api/core", () => ({
	invoke: (command: string, arguments_: Record<string, unknown>) =>
		backend.invoke?.(command, arguments_),
	Channel: class {
		onmessage = () => {};
	},
}));
// As the real store does, this one tells every session of the window about
// each write.
vi.mock("./agentChatSubmissionStore", async () => {
	const { agentChatSubmissionKey } = await import("./agentChatSubmission");
	const stored = new Map<string, AgentChatSubmission>();
	const tell = () => {
		for (const changed of backend.storeChanged) changed();
	};
	return {
		agentChatSubmissionStore: {
			subscribe: (onChanged: () => void) => {
				backend.storeChanged.add(onChanged);
				return () => backend.storeChanged.delete(onChanged);
			},
			list: async (agentId: string, session: string) =>
				[...stored.values()].filter(
					(input) =>
						input.agentId === agentId &&
						input.request.interactionSessionId === session,
				),
			put: async (input: AgentChatSubmission) => {
				stored.set(agentChatSubmissionKey(input), input);
				tell();
			},
			remove: async (input: AgentChatSubmission) => {
				stored.delete(agentChatSubmissionKey(input));
				tell();
			},
		},
	};
});
vi.mock("@/store", () => ({ useStore: { getState: () => ({ agents: [] }) } }));

const ROUTE = testDureBackendRouteAuthority("backend-local", "generation-1");
const sessionOf = (agentId: string) => `interaction-${agentId}`;

function page(agentId: string) {
	return {
		binding: {
			schemaVersion: 1,
			interactionSessionId: sessionOf(agentId),
			agentId,
			providerId: "claude",
			executionProfile: { kind: "provider_default" },
			providerConversationRef: null,
			runtime: { runtimeGeneration: "runtime-1", providerEpoch: "query-1" },
			timelineEpoch: "timeline-1",
			bindingRevision: 1,
			historyComplete: true,
			createdAtMs: 10,
			updatedAtMs: 10,
		},
		rows: [],
		liveText: [],
		pendingRequests: [],
		activeTurn: null,
		recovery: null,
		latestFailure: null,
		goal: null,
		queuedInputs: {
			interactionSessionId: sessionOf(agentId),
			inputs: [],
			nextAfter: null,
		},
		finalCursor: { epoch: "timeline-1", sequence: 0 },
		hasMore: false,
	};
}

function answer(result: Record<string, unknown>) {
	return {
		schemaVersion: 1,
		backendId: ROUTE.backend.id,
		backendGeneration: ROUTE.backend.generation,
		routeAuthority: ROUTE,
		result: { schemaVersion: 1, ...result },
	};
}

describe("the Chat sessions of one backend", () => {
	it("stay connected when concurrent sends read at once and the newest read is answered first (#3632)", async () => {
		/** The reads waiting at the backend, in the order they were asked. */
		const reads: (() => void)[] = [];
		backend.invoke = async (command, arguments_) => {
			if (command === "dure_backend_unsubscribe") return undefined;
			const body = arguments_.body as {
				agentId?: string;
				interactionSessionId?: string;
			};
			const agentId =
				body.agentId ??
				String(body.interactionSessionId).replace("interaction-", "");
			const read = answer({ read: { type: "page", page: page(agentId) } });
			if (command === "dure_backend_subscribe") return read;
			switch (arguments_.operation) {
				case "agent_conversation.inspect":
					return answer({ binding: page(agentId).binding });
				case "agent_conversation.read":
					return new Promise((resolve) => reads.push(() => resolve(read)));
				case "agent_conversation.deliver_input":
					return answer({
						delivery: "started",
						input: { kind: "turn", receipt: { intent: body } },
					});
				default:
					throw new Error(`unexpected ${String(arguments_.operation)}`);
			}
		};
		const answerReadsNewestFirst = async () => {
			for (let quiet = 0; quiet < 2; ) {
				await new Promise((resolve) => setTimeout(resolve, 0));
				const answerRead = reads.pop();
				answerRead?.();
				quiet = answerRead ? 0 : quiet + 1;
			}
		};
		const sessions = ["agent-1", "agent-2"].map((agentId) => ({
			agentId,
			chat: acquireAgentChatSession({
				agentId,
				backendProfileId: "local",
				interactionSessionId: sessionOf(agentId),
			}).controller,
		}));
		await vi.waitFor(() =>
			expect(sessions.map(({ chat }) => chat.getSnapshot().phase)).toEqual([
				"ready",
				"ready",
			]),
		);
		const reconnected = new Set<string>();
		for (const { agentId, chat } of sessions) {
			chat.subscribe(() => {
				if (chat.getSnapshot().reconnecting) reconnected.add(agentId);
			});
		}

		try {
			// A write for one Chat no longer causes the other Chat to read.
			await Promise.all(
				sessions.map(({ chat }) => chat.send("An ordinary message.")),
			);
			await vi.waitFor(() => expect(reads).toHaveLength(2));
			await answerReadsNewestFirst();
			expect([...reconnected]).toEqual([]);
			expect(sessions.map(({ chat }) => chat.getSnapshot().error)).toEqual([
				undefined,
				undefined,
			]);
		} finally {
			for (const { chat } of sessions) chat.stop();
		}
	});
});
