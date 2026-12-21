// @vitest-environment jsdom

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentChatSessionView } from "@/components/agents/chat/useAgentChatSession";
import { TooltipProvider } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import { chatComposerSessionFixture } from "@/test/chatComposerFixtures";
import type { Agent } from "@/types";

const mocks = vi.hoisted(() => ({
	chatSession: vi.fn<() => AgentChatSessionView>(),
}));

vi.mock("@/components/agents/chat/useAgentChatSession", () => ({
	useAgentChatSession: () => mocks.chatSession(),
}));

import { WorkConversation } from "@/components/work/WorkConversation";

const chatty: Agent = {
	id: "chatty",
	name: "chatty",
	provider: "claude",
	projectId: "p-app",
	sessionId: "",
	sessionKind: "pty",
	worktreePath: "/app",
	branch: "main",
	interactionProfile: "structured_chat_v1",
};

function chattySession(): AgentChatSessionView {
	const fixture = chatComposerSessionFixture("claude");
	const page = fixture.page!;
	return {
		...fixture,
		draftIdentity: {
			agentId: "chatty",
			backendProfileId: "local",
			interactionSessionId: "interaction-chatty",
		},
		page: {
			...page,
			binding: {
				...page.binding,
				agentId: "chatty",
				interactionSessionId: "interaction-chatty",
			},
			pendingRequests: [],
		},
	};
}

describe("WorkConversation", () => {
	beforeEach(() => {
		mocks.chatSession.mockReset();
	});

	afterEach(() => {
		cleanup();
	});

	it.each(["waiting_owner", "stop_requested", "unconfirmed"] as const)(
		"renders remote %s evidence without inferring a result",
		(delivery) => {
			const running = chattySession();
			const page = running.page!;
			page.place = { kind: "cloud" };
			page.binding.providerId = "antigravity";
			page.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
			running.activeTurn = page.activeTurn;
			page.rows = [
				{
					cursor: page.rows[0].cursor,
					item: {
						...page.rows[0].item,
						...page.activeTurn,
						body: {
							type: "provider_evidence",
							namespace: "antigravity",
							kind: "cloud_delivery",
							value: { delivery },
						},
					},
				},
			];
			mocks.chatSession.mockReturnValue(running);
			render(
				<TooltipProvider>
					<WorkConversation agent={chatty} />
				</TooltipProvider>,
			);
			expect(
				screen.getByText(t(`work.cloud.remote.${delivery}`)),
			).toBeTruthy();
			expect(screen.queryByText(t("work.cloud.remote.result"))).toBeNull();
			expect(screen.queryByText(t("work.cloud.remote.canceled"))).toBeNull();
		},
	);
});
