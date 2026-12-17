// @vitest-environment jsdom
import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { publishConversationTitle } from "@/lib/agents/chat/conversationPresentationState";
import { setLang, t } from "@/lib/i18n";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";
import { useConversationContinuation } from "./useConversationContinuation";

// dure runs resume --conversation without --name: a made-up handle, no
// chosen title, the same conversation and folder as the Agent it continues.
const ended = managedAgentFixture({
	id: "ended",
	name: "claude-resume-1a2b",
	provider: "claude",
	worktreePath: "/repo/fix-flaky",
	conversationId: "conversation-1",
});
const resumed = managedAgentFixture({
	id: "resumed",
	name: "claude-resume-3c4d",
	provider: "claude",
	worktreePath: "/repo/fix-flaky",
	conversationId: "conversation-1",
	sessionId: "session-2",
	runtimeBinding: managedBindingFixture({ sessionId: "session-2" }),
});

function show(agents: Agent[]) {
	act(() =>
		useStore.setState({
			agents,
			sessionAgentRuntimeState: {
				"session-2": {
					terminalEpoch: "epoch-2",
					revision: "1",
					observedThroughOutputSeq: "1",
					source: "provider_event",
					lifecycle: "running",
					activity: "waiting",
					attention: "none",
					turnCompletedCount: "1",
				},
			},
		}),
	);
	return renderHook(() => useConversationContinuation(agents[0])).result;
}

describe("useConversationContinuation", () => {
	beforeEach(() => setLang("en"));
	afterEach(() => {
		setLang("ko");
		useStore.setState({ agents: [], sessionAgentRuntimeState: {} });
	});

	it("names the running Agent by the title its row shows", () => {
		const result = show([ended, { ...resumed, displayName: "Resumed" }]);
		expect(result.current).toEqual({ agentId: "resumed", name: "Resumed" });
	});

	it("says another Agent with the same name when both rows show one title", () => {
		// Titled from the shared folder, never from the handles nobody sees.
		const result = show([ended, resumed]);
		expect(result.current).toEqual({
			agentId: "resumed",
			name: t("terminal.recovery.sameNameAgent"),
		});
		// Titled by the conversation both Agents read.
		act(() => {
			publishConversationTitle("ended", "Fix the flaky test");
			publishConversationTitle("resumed", "Fix the flaky test");
		});
		expect(result.current?.name).toBe(t("terminal.recovery.sameNameAgent"));
	});

	it("is undefined while nothing else runs the conversation", () => {
		expect(show([ended]).current).toBeUndefined();
	});
});
