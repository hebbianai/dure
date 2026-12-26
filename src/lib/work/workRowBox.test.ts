import { describe, expect, it } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { nativeConversationRecord } from "@/lib/agents/nativeConversationView";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import {
	workChatPrompt,
	workPromptAway,
	workPromptListed,
	workPromptRecord,
	workPromptShown,
	workRowBox,
} from "@/lib/work/workRowBox";
import { agentFixture, managedAgentFixture, managedBindingFixture, stopFenceFixture } from "@/test/agentFixtures";

/** A local terminal agent whose provider's conversation is recorded for the
 * terminal generation `epoch-1`. */
const codex = managedAgentFixture({
	runtimeBinding: managedBindingFixture({
		conversationIdentity: {
			...stopFenceFixture({ terminalEpoch: "epoch-1" }),
			schemaVersion: 1,
			sessionId: "session-1",
			workspaceId: "workspace-1",
			revision: "1",
			observedThroughOutputSeq: "1",
			source: "provider_event",
			providerId: "codex",
			conversationId: "conversation-1",
		},
	}),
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

describe("workRowBox", () => {
	it("offers a first message to a resting terminal instead of its read-only history", () => {
		const before = useAgentAttention.getState();
		const child = { ...codex, runParent: { agentId: "lead" } };
		try {
			useAgentAttention.setState({ restingSince: { [codex.id]: 5 } });
			expect(workRowBox({ written: false, app: child }, undefined)).toBe("writeFirst");
			expect(workRowBox({ written: true, app: child }, undefined)).toBe("conversation");
			expect(workRowBox({ written: false, app: child }, running)).toBe("agentWork");
			expect(workRowBox({ written: false, app: codex }, undefined)).toBe("agentWork");
		} finally {
			useAgentAttention.setState(before, true);
		}
	});

	it("is the person's conversation once the agent wrote, else the agent's own work where its provider shows it here", () => {
		expect(workRowBox({ written: true, app: codex }, running)).toBe("conversation");
		expect(workRowBox({ written: false }, undefined)).toBe("conversation");
		expect(workRowBox({ written: false, app: codex }, running)).toBe("agentWork");
		expect(workRowBox({ written: false, app: agentFixture({ provider: "gemini" }) }, undefined)).toBe("writeFirst");
	});
});

/** The conversation the column reads for the agent, and the one of it that
 * the column shows the composer for. */
const recordOf = (runtime: HmuxAgentRuntimeState | undefined, state: AgentDisplayState, agent = codex) =>
	nativeConversationRecord(agent, runtime, state);
const promptOf = (runtime: HmuxAgentRuntimeState | undefined, state: AgentDisplayState, agent = codex) =>
	workPromptRecord(recordOf(runtime, state, agent), state);

describe("workPromptRecord", () => {
	it("is the running conversation the column shows the agent's composer for, also while that composer takes no prompt", () => {
		const record = recordOf(running, "waiting");
		expect(record).toMatchObject({ kind: "live", terminalEpoch: "epoch-1" });
		expect(workPromptRecord(record, "waiting")).toBe(record);
		for (const state of ["working", "blocked", "input", "error"] as const) {
			expect(promptOf(running, state)?.kind).toBe("live");
		}
	});

	it("is none where the column shows the terminal alone, an ended session, or that the provider is signed out", () => {
		// Signed out: the composer's place says so.
		expect(recordOf(running, "signedOut")?.kind).toBe("live");
		expect(promptOf(running, "signedOut")).toBeUndefined();
		// Ended: its last conversation is only read.
		expect(recordOf({ ...running, lifecycle: "exited" }, "exited")?.kind).toBe("ended");
		expect(promptOf({ ...running, lifecycle: "exited" }, "exited")).toBeUndefined();
		expect(promptOf(undefined, "exited")).toBeUndefined();
		// Not reported yet, another terminal generation's, or no recorded
		// conversation: the terminal.
		expect(promptOf(undefined, "unknown")).toBeUndefined();
		expect(promptOf({ ...running, terminalEpoch: "epoch-2" }, "waiting")).toBeUndefined();
		expect(promptOf(running, "waiting", managedAgentFixture())).toBeUndefined();
	});
});

describe("workPromptAway", () => {
	const away = (runtime: HmuxAgentRuntimeState | undefined, state: AgentDisplayState) =>
		workPromptAway(recordOf(runtime, state), state);

	it("is a column without its composer only while the agent's Host says nothing of its running conversation", () => {
		// No report yet, a program not running yet, another terminal generation
		// than the agent's record names: nothing ended by any of them.
		expect(away(undefined, "waiting")).toBe(true);
		expect(away(undefined, "unknown")).toBe(true);
		expect(away({ ...running, lifecycle: "starting" }, "connecting")).toBe(true);
		expect(away({ ...running, terminalEpoch: "epoch-2" }, "working")).toBe(true);
	});

	it("is not one that shows its composer, nor one whose session ended or signed out", () => {
		expect(away(running, "waiting")).toBe(false);
		expect(away(running, "signedOut")).toBe(false);
		expect(away(undefined, "signedOut")).toBe(false);
		expect(away({ ...running, lifecycle: "exited" }, "exited")).toBe(false);
		// Also one that ended, or signed out, with no conversation to show.
		expect(workPromptAway(undefined, "exited")).toBe(false);
		expect(workPromptAway(undefined, "signedOut")).toBe(false);
	});
});

describe("workChatPrompt", () => {
	it("offers a Chat agent's composer whatever its session says of Send", () => {
		for (const state of ["waiting", "working", "blocked", "input", "error", "signedOut", "connecting"] as const) {
			expect(workChatPrompt(state)).toBe("listed");
		}
	});

	it("offers none once its runtime ended, and only keeps it while nothing says how it is", () => {
		expect(workChatPrompt("exited")).toBeUndefined();
		expect(workChatPrompt("unknown")).toBe("away");
	});
});

describe("workPromptListed", () => {
	const listed = (turnCompletedCount: string | undefined) => {
		const record = promptOf({ ...running, turnCompletedCount }, "waiting");
		if (!record) throw new Error("the column shows this agent no composer");
		return workPromptListed(record);
	};

	it("offers no composer of a fresh agent, whose Host has finished no turn, without a read", () => {
		expect(listed("0")).toBe(false);
		// An older Host reports no count: nothing says a turn finished.
		expect(listed(undefined)).toBe(false);
	});

	it("offers the composer once the Host has finished one turn", () => {
		expect(listed("1")).toBe(true);
		expect(listed("3")).toBe(true);
	});
});

describe("workPromptShown", () => {
	const page = (more: Partial<{ rows: unknown[]; liveText: unknown[]; hasMore: boolean }> = {}) => ({
		rows: [],
		liveText: [],
		hasMore: false,
		...more,
	});

	it("waits for the first read, then shows the composer only with something of the conversation to show", () => {
		expect(workPromptShown(undefined, false)).toBe("reading");
		expect(workPromptShown(page({ rows: [{}] }), false)).toBe(true);
		expect(workPromptShown(page({ liveText: [{}] }), false)).toBe(true);
		expect(workPromptShown(page({ hasMore: true }), false)).toBe(true);
		// Nothing read of it, it can't be shown, or it can't be read: the terminal.
		expect(workPromptShown(page(), false)).toBe(false);
		expect(workPromptShown(null, false)).toBe(false);
		expect(workPromptShown(undefined, true)).toBe(false);
	});
});
