import { describe, expect, it } from "vitest";
import type { ProviderConversationRecord } from "@/lib/agents/providerConversationDiscovery";
import {
	agentRowActivityAt,
	indexUnopenedAgentConversations,
	resolveUnopenedAgentTitle,
	unopenedAgentConversation,
} from "@/lib/spaces/unopenedAgentPresentation";
import type { Agent, Project } from "@/types";

const agent: Agent = {
	id: "agent-1",
	name: "agent-slug",
	provider: "claude",
	projectId: "project-local",
	worktreePath: "/repo/.worktrees/agent-slug",
	branch: "agent/agent-slug",
	sessionId: "session-1",
	sessionKind: "pty",
	conversationId: "conversation-1",
};

const localProject: Project = {
	id: "project-local",
	name: "Repo",
	path: "/repo",
	kind: "local",
	isRepo: true,
};

function record(
	overrides: Partial<ProviderConversationRecord> = {},
): ProviderConversationRecord {
	return {
		provider: "claude",
		id: "conversation-1",
		cwd: "/repo/.worktrees/agent-slug",
		title: "Provider thread title",
		mtime: 100,
		resumeCapability: "exact",
		executionLocation: "local",
		...overrides,
	};
}

describe("unopened agent conversation projection", () => {
	it("uses semantic activity even without a provider inventory entry", () => {
		expect(agentRowActivityAt()).toBeUndefined();
		expect(agentRowActivityAt(undefined, 1_788_615_558_095)).toBe(1_788_615_558_095);
		expect(agentRowActivityAt({ text: "Actual earlier work", at: 1_788_396_429_463 })).toBe(1_788_396_429_463);
		expect(agentRowActivityAt({ text: "Latest prompt", at: 120_000 }, 100_000)).toBe(120_000);
	});

	it("joins only the exact provider and execution location identity", () => {
		const exact = record();
		const index = indexUnopenedAgentConversations([
			record({ executionLocation: "ssh", hostId: "host-1", title: "Remote" }),
			record({ provider: "codex", title: "Other provider" }),
			exact,
		]);

		expect(unopenedAgentConversation(index, agent, localProject)).toBe(exact);
	});

	it("uses pane title precedence", () => {
		const conversation = record({ mtime: 500 });
		expect(
			resolveUnopenedAgentTitle({
				agent,
				liveConversationTitle: "Live thread title",
				liveSessionTitle: "Terminal session title",
				conversation,
			}),
		).toBe("Live thread title");

		expect(
			resolveUnopenedAgentTitle({
				agent: { ...agent, displayName: "My review" },
				liveConversationTitle: "Live thread title",
				conversation,
			}),
		).toBe("My review");
	});

	it("falls through opaque identities to session and history titles", () => {
		expect(
			resolveUnopenedAgentTitle({
				agent,
				liveConversationTitle: "conversation-1",
				liveSessionTitle: "Terminal session title",
				conversation: record(),
			}),
		).toBe("Terminal session title");
	});

	it("does not replace a useful agent folder name with a provider fallback", () => {
		expect(
			resolveUnopenedAgentTitle({
				agent,
				conversation: record({ title: "Claude Code" }),
			}),
		).toBe("agent-slug");
	});
});
