// @vitest-environment jsdom

import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChatComposer } from "@/components/agents/chat/ChatComposer";
import { ChatContextIndicator } from "@/components/agents/chat/ChatContextIndicator";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type {
	AgentTimelineItemBodyV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationContract";
import { CONTEXT_USAGE_EVIDENCE_KIND } from "@/lib/agents/chat/contextUsage";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
	readText: vi.fn(async () => ""),
	writeText: vi.fn(async () => {}),
}));

function makeRow(
	sequence: number,
	body: AgentTimelineItemBodyV1,
): AgentTimelineRowV1 {
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `item-${sequence}`,
			turnId: null,
			clientMessageId: null,
			providerMessageId: null,
			createdAtMs: sequence * 1_000,
			body,
		},
	};
}

function sessionWithRows(
	agentId: string,
	interactionSessionId: string,
	extraRows: AgentTimelineRowV1[],
	providerId = "claude",
): AgentChatSessionView {
	const base = chatComposerSessionFixture(providerId);
	return {
		...base,
		draftIdentity: {
			agentId,
			backendProfileId: "local",
			interactionSessionId,
		},
		page: {
			...base.page!,
			binding: {
				...base.page!.binding,
				agentId,
				interactionSessionId,
				executionProfile: {
					kind: "credential_reference",
					reference_id: "shared-account",
					credential_generation: "gen-1",
				},
			},
			rows: [...base.page!.rows, ...extraRows],
		},
	};
}

beforeEach(() => {
	useStore.setState({ agents: [] });
});

afterEach(() => {
	cleanup();
	useStore.setState({ agents: [] });
});

describe("ChatContextIndicator", () => {
	it("omits the indicator when the runtime reports no context usage and never blocks sending", async () => {
		const view = sessionWithRows("agent-1", "interaction-1", []);
		render(<ChatComposer session={view} disabled={false} />);
		expect(
			document.querySelector('[data-slot="chat-context-indicator"]'),
		).toBeNull();

		const input = screen.getByRole("textbox");
		fireEvent.change(input, { target: { value: "Hello without context data" } });
		const sendButton = screen.getByRole("button", {
			name: t("agents.chat.send"),
		}) as HTMLButtonElement;
		expect(sendButton.disabled).toBe(false);
		fireEvent.click(sendButton);
		await waitFor(() => {
			expect(view.send).toHaveBeenCalledWith(
				"Hello without context data",
				expect.any(Function),
			);
		});
	});

	it("shows usage beside the composer and explains the numbers and conversation on inspection", () => {
		useStore.setState({
			agents: [
				{
					id: "agent-1",
					name: "auth-fix",
					provider: "claude",
					workspaceId: "ws-1",
					status: "idle",
				} as never,
			],
		});
		const view = sessionWithRows("agent-1", "interaction-1", [
			makeRow(2, {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind: "conversation_title",
				value: { title: "Fix token refresh" },
			}),
			makeRow(3, {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind: CONTEXT_USAGE_EVIDENCE_KIND,
				value: {
					usedTokens: 84_000,
					capacityTokens: 200_000,
					model: "claude-opus-4-6",
				},
			}),
		]);
		render(<ChatComposer session={view} disabled={false} />);

		const indicator = document.querySelector(
			'[data-slot="chat-context-indicator"]',
		) as HTMLButtonElement;
		expect(indicator).not.toBeNull();
		expect(indicator.textContent).toBe(
			t("agents.chat.context.compact", { percent: 42 }),
		);
		expect(indicator.getAttribute("aria-label")).toBe(
			t("agents.chat.context.label", { percent: 42 }),
		);

		fireEvent.click(indicator);
		const tooltip = document.querySelector('[data-slot="tooltip-content"]');
		expect(tooltip?.textContent).toContain(
			t("agents.chat.context.label", { percent: 42 }),
		);
		expect(tooltip?.textContent).toContain("auth-fix · Fix token refresh");
		expect(tooltip?.textContent).toContain(
			t("agents.chat.context.tokens", {
				used: "84k",
				capacity: "200k",
				remaining: "116k",
			}),
		);
		expect(tooltip?.textContent).toContain(
			t("agents.chat.context.conversationNote"),
		);
	});

	it("shows independent readings for two agents on the same account and never leaks on switch", () => {
		const agentA = sessionWithRows("agent-a", "sess-a", [
			makeRow(2, {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind: CONTEXT_USAGE_EVIDENCE_KIND,
				value: { usedTokens: 30_000, capacityTokens: 200_000 },
			}),
		]);
		const agentB = sessionWithRows("agent-b", "sess-b", [
			makeRow(2, {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind: CONTEXT_USAGE_EVIDENCE_KIND,
				value: { usedTokens: 170_000, capacityTokens: 200_000 },
			}),
		]);

		const { rerender } = render(
			<>
				<ChatContextIndicator session={agentA} />
				<ChatContextIndicator session={agentB} />
			</>,
		);
		const buttons = Array.from(
			document.querySelectorAll('[data-slot="chat-context-indicator"]'),
		);
		expect(buttons.map((button) => button.textContent)).toEqual(["15%", "85%"]);

		// Mid-switch: draftIdentity moved to agent-c while page still holds agent-a's rows.
		rerender(
			<ChatContextIndicator
				session={{
					...agentA,
					draftIdentity: {
						agentId: "agent-c",
						backendProfileId: "local",
						interactionSessionId: "sess-c",
					},
				}}
			/>,
		);
		expect(
			document.querySelector('[data-slot="chat-context-indicator"]'),
		).toBeNull();
	});

	it("clears the stale number after summarization and refreshes on a new observation", () => {
		const stale = sessionWithRows("agent-1", "interaction-1", [
			makeRow(2, {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind: CONTEXT_USAGE_EVIDENCE_KIND,
				value: { usedTokens: 180_000, capacityTokens: 200_000 },
			}),
			makeRow(3, {
				type: "conversation_summary",
				markdown: "Summary",
				trigger: "manual",
			}),
		]);
		const { rerender } = render(<ChatContextIndicator session={stale} />);
		const indicator = document.querySelector(
			'[data-slot="chat-context-indicator"]',
		) as HTMLButtonElement;
		expect(indicator).not.toBeNull();
		expect(indicator.textContent).toBe("—");
		expect(indicator.textContent).not.toContain("90%");
		expect(indicator.getAttribute("aria-label")).toBe(
			t("agents.chat.context.unavailable"),
		);

		fireEvent.click(indicator);
		expect(
			document.querySelector('[data-slot="tooltip-content"]')?.textContent,
		).toContain(t("agents.chat.context.staleSummarized"));

		const refreshed = sessionWithRows("agent-1", "interaction-1", [
			makeRow(2, {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind: CONTEXT_USAGE_EVIDENCE_KIND,
				value: { usedTokens: 180_000, capacityTokens: 200_000 },
			}),
			makeRow(3, {
				type: "conversation_summary",
				markdown: "Summary",
				trigger: "manual",
			}),
			makeRow(4, {
				type: "provider_evidence",
				namespace: "provider.claude",
				kind: CONTEXT_USAGE_EVIDENCE_KIND,
				value: { usedTokens: 28_000, capacityTokens: 200_000 },
			}),
		]);
		rerender(<ChatContextIndicator session={refreshed} />);
		expect(
			document.querySelector('[data-slot="chat-context-indicator"]')?.textContent,
		).toBe("14%");
	});
});
