import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { nativeAgentChatDraftIdentity } from "@/lib/agents/chat/nativeAgentChat";
import { chosenAgentTitle } from "@/lib/workspace/pane/paneTitle";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";
import {
	continuationProof,
	proveContinuation,
	useContinuationProofs,
} from "./conversationContinuationProof";
import { installConversationContinuationRuntime } from "./conversationContinuationRuntime";
import { useContinuedConversations } from "./continuedConversations";
import { useConversationWriterChecks } from "./conversationWriterCheck";

const agentOn = (id: string, patch: Partial<Agent> = {}) =>
	managedAgentFixture({
		id,
		name: id,
		provider: "claude",
		conversationId: "conversation-1",
		sessionId: `session-${id}`,
		runtimeBinding: managedBindingFixture({ sessionId: `session-${id}` }),
		...patch,
	});
const lead = agentOn("lead", { displayName: "ai quant lead" });
const resumed = agentOn("claude-1", { nameSupplied: true });
const identity = (conversationId: string) => ({
	sessionId: "session-claude-1",
	workspaceId: "workspace-1",
	providerId: "claude" as const,
	conversationId,
});
const proof = () =>
	continuationProof(useContinuationProofs.getState().proofs, resumed);
const names = () =>
	useStore.getState().agents.map(({ displayName }) => displayName);

let stop: (() => void) | undefined;
beforeEach(() => {
	vi.useFakeTimers();
	useContinuationProofs.setState({ proofs: {} });
	useContinuedConversations.setState({ continued: {} });
	useStore.setState({
		agents: [lead],
		agentActivity: { lead: "exited" },
		sessionAgentRuntimeState: {},
	});
});
afterEach(() => {
	stop?.();
	stop = undefined;
	vi.useRealTimers();
	useStore.setState({ agents: [], agentActivity: {} });
});

describe("proveContinuation", () => {
	it("asks the Host once and follows only its answer", async () => {
		const inspect = vi.fn().mockResolvedValue(identity("conversation-1"));
		proveContinuation(resumed, inspect);
		proveContinuation(resumed, inspect);
		expect(proof()).toBe("checking");
		await vi.advanceTimersByTimeAsync(0);
		expect(proof()).toBe("proven");
		expect(inspect).toHaveBeenCalledOnce();
	});

	it("does not take a saved ID for proof when the Host names another conversation", async () => {
		const inspect = vi.fn().mockResolvedValue(identity("conversation-9"));
		proveContinuation(resumed, inspect);
		await vi.advanceTimersByTimeAsync(60_000);
		expect(proof()).toBe("unproven");
		expect(inspect).toHaveBeenCalledOnce();
	});

	it("asks again while the provider is still starting", async () => {
		const inspect = vi
			.fn()
			.mockRejectedValueOnce(new Error("not named yet"))
			.mockResolvedValue(identity("conversation-1"));
		proveContinuation(resumed, inspect);
		await vi.advanceTimersByTimeAsync(0);
		expect(proof()).toBe("unproven");
		await vi.advanceTimersByTimeAsync(1_000);
		expect(proof()).toBe("proven");
	});
});

describe("installConversationContinuationRuntime", () => {
	const proves = (conversationId: string) => (agent: Agent) =>
		proveContinuation(agent, async () => identity(conversationId));
	const continueIt = () =>
		useStore.setState((state) => ({
			agents: [...state.agents, resumed],
			agentActivity: { ...state.agentActivity, "claude-1": "waiting" },
		}));

	it("moves the name with nothing open, once the Host proves the conversation", async () => {
		stop = installConversationContinuationRuntime(proves("conversation-1"));
		continueIt();
		expect(names()).toEqual(["ai quant lead", undefined]);
		await vi.advanceTimersByTimeAsync(0);
		expect(names()).toEqual(["ai quant lead (1)", "ai quant lead"]);
	});

	it("carries unsent text along with nothing open", async () => {
		useStore.setState({ chatDrafts: {}, chatDraftMoves: {}, chatDraftEpochs: {} });
		useStore
			.getState()
			.updateChatDraft(nativeAgentChatDraftIdentity(lead), () => ({
				text: "not sent yet",
				attachments: [],
			}));
		stop = installConversationContinuationRuntime(proves("conversation-1"));
		continueIt();
		expect(Object.keys(useStore.getState().chatDrafts)).toEqual(["lead"]);
		await vi.advanceTimersByTimeAsync(0);
		expect(
			Object.values(useStore.getState().chatDrafts["claude-1"] ?? {}),
		).toEqual([{ text: "not sent yet", attachments: [] }]);
		expect(useStore.getState().chatDrafts.lead).toBeUndefined();
	});

	it("moves a name left behind before the app started", async () => {
		continueIt();
		stop = installConversationContinuationRuntime(proves("conversation-1"));
		await vi.advanceTimersByTimeAsync(0);
		expect(names()).toEqual(["ai quant lead (1)", "ai quant lead"]);
	});

	it("moves a Run's own name that its backend reports late, once", async () => {
		const canonicalSpawn = {
			schemaVersion: 1 as const,
			backendProfileId: "local",
			operationId: "operation-1",
		};
		const run = agentOn("lead", { name: "lead-auth", canonicalSpawn });
		useStore.setState({ agents: [run] });
		stop = installConversationContinuationRuntime(proves("conversation-1"));
		useStore.setState({
			agents: [
				run,
				{
					...resumed,
					name: "lead-auth",
					nameSupplied: undefined,
					canonicalSpawn: { ...canonicalSpawn, operationId: "operation-2" },
				},
			],
			agentActivity: { lead: "exited", "claude-1": "waiting" },
		});
		await vi.advanceTimersByTimeAsync(0);
		expect(names()).toEqual([undefined, undefined]);
		// Acted on all the same: a backend may never say whether it was given.
		expect(useContinuedConversations.getState().continued).toEqual({
			lead: { nextAgentId: "claude-1", nameAwaited: true },
		});
		useStore.setState((state) => ({
			agents: state.agents.map((agent) =>
				agent.id === "lead" ? { ...agent, nameSupplied: true } : agent,
			),
		}));
		expect(useStore.getState().agents.map(chosenAgentTitle)).toEqual([
			"lead-auth (1)",
			"lead-auth",
		]);
		expect(useContinuedConversations.getState().continued).toEqual({
			lead: {
				nextAgentId: "claude-1",
				passedOn: { title: "lead-auth", leftAs: "lead-auth (1)" },
			},
		});
		// Any later change finds it done.
		useStore.setState((state) => ({ agentActivity: { ...state.agentActivity } }));
		expect(useStore.getState().agents.map(chosenAgentTitle)).toEqual([
			"lead-auth (1)",
			"lead-auth",
		]);
	});

	it("shows the Agent in the view the conversation was read in", async () => {
		useStore.setState({ agents: [{ ...lead, nativeView: "conversation" }] });
		stop = installConversationContinuationRuntime(proves("conversation-1"));
		continueIt();
		await vi.advanceTimersByTimeAsync(0);
		expect(useStore.getState().agents[1]?.nativeView).toBe("conversation");
	});

	describe("asking who holds an ended conversation", () => {
		const asked = () => {
			const order: string[] = [];
			let running = 0;
			const check = vi.fn(async (agent: Agent) => {
				running += 1;
				expect(running).toBe(1);
				await Promise.resolve();
				order.push(agent.id);
				running -= 1;
			});
			return { order, check };
		};
		beforeEach(() => useConversationWriterChecks.setState({ checks: {} }));

		it("asks for every Agent that had ended when the app started, one by one", async () => {
			const other = agentOn("other", { conversationId: "conversation-2" });
			const live = agentOn("live", { conversationId: "conversation-3" });
			useStore.setState({
				agents: [lead, other, live],
				agentActivity: { lead: "exited", other: "exited", live: "waiting" },
			});
			const { order, check } = asked();
			stop = installConversationContinuationRuntime(vi.fn(), check);
			await vi.advanceTimersByTimeAsync(0);
			expect(order).toEqual(["lead", "other"]);
		});

		it("asks once about an old ending that is only observed after the start", async () => {
			useStore.setState({ agentActivity: {} });
			const { order, check } = asked();
			stop = installConversationContinuationRuntime(vi.fn(), check);
			useStore.setState({ agentActivity: { lead: "exited" } });
			await vi.advanceTimersByTimeAsync(60_000);
			expect(order).toEqual(["lead"]);
		});

		it("asks when a session ends, once, and not where an Agent goes on already", async () => {
			useStore.setState({ agentActivity: { lead: "waiting" } });
			const { order, check } = asked();
			stop = installConversationContinuationRuntime(vi.fn(), check);
			await vi.advanceTimersByTimeAsync(0);
			expect(order).toEqual([]);
			useStore.setState({ agentActivity: { lead: "exited" } });
			useStore.setState({ agentActivity: { lead: "exited" } });
			await vi.advanceTimersByTimeAsync(0);
			expect(order).toEqual(["lead"]);
			// An account move starts its session after this one ended.
			await vi.advanceTimersByTimeAsync(15_000);
			expect(order).toEqual(["lead", "lead"]);
			expect(check).toHaveBeenLastCalledWith(lead, { again: true });

			useStore.setState({
				agents: [agentOn("again"), resumed],
				agentActivity: { again: "exited", "claude-1": "waiting" },
			});
			await vi.advanceTimersByTimeAsync(60_000);
			expect(order).toEqual(["lead", "lead"]);
		});
	});

	it("moves nothing while the ended Agent's conversation is unproven", async () => {
		stop = installConversationContinuationRuntime(proves("conversation-9"));
		continueIt();
		await vi.advanceTimersByTimeAsync(60_000);
		expect(names()).toEqual(["ai quant lead", undefined]);
	});

	it("moves nothing when two Agents run the conversation", async () => {
		stop = installConversationContinuationRuntime(proves("conversation-1"));
		useStore.setState({
			agents: [lead, resumed, agentOn("claude-2")],
			agentActivity: {
				lead: "exited",
				"claude-1": "waiting",
				"claude-2": "waiting",
			},
		});
		await vi.advanceTimersByTimeAsync(0);
		expect(names()).toEqual(["ai quant lead", undefined, undefined]);
	});
});
