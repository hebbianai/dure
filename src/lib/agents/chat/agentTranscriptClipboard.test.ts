import { describe, expect, it, vi } from "vitest";
import {
	copyAgentTranscriptToClipboard,
	copyProviderTranscriptToClipboard,
	createPaneTranscriptCopyAction,
} from "@/lib/agents/chat/agentTranscriptClipboard";
import { createDureAgentConversationClient } from "@/lib/ipc/dureAgentConversation";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { Agent } from "@/types";
import {
	collectAgentTranscript,
	formatAgentTranscript,
} from "../../../../cli/lib/agent-transcript.mjs";

const binding = {
	schemaVersion: 1 as const,
	interactionSessionId: "interaction-1",
	agentId: "agent-1",
	providerId: "codex",
	executionProfile: { kind: "provider_default" as const },
	providerConversationRef: "thread-1",
	runtime: { runtimeGeneration: "runtime-1", providerEpoch: "provider-1" },
	timelineEpoch: "timeline-1",
	bindingRevision: 1,
	historyComplete: true,
	createdAtMs: 1,
	updatedAtMs: 1,
};

describe("agent transcript clipboard adapter", () => {
	it.each(["codex", "antigravity"])("exposes the pane action only for an exact local %s authority", (provider) => {
		const agent = {
			id: "agent-native",
			provider,
			sessionKind: "pty",
			conversationId: "stale-conversation",
			runtimeBinding: { source: "local" },
		} as unknown as Agent;

		expect(
			createPaneTranscriptCopyAction(agent, {
				source: "local",
				conversationIdentity: {
					providerId: provider,
					conversationId: "conversation-exact",
				},
			}),
		).toEqual(expect.any(Function));
		expect(createPaneTranscriptCopyAction(agent)).toBeUndefined();
	});

	it("copies the shared Markdown projection from the committed backend profile", async () => {
		const read = vi.fn().mockResolvedValue({
			read: {
				type: "page",
				page: {
					binding,
					rows: [
						{
							cursor: { epoch: "timeline-1", sequence: 1 },
							item: {
								itemId: "item-1",
								turnId: null,
								clientMessageId: null,
								providerMessageId: null,
								body: { type: "message", role: "assistant", markdown: "done" },
								createdAtMs: 1,
							},
						},
					],
					liveText: [],
					pendingRequests: [],
					activeTurn: null,
					recovery: null,
					latestFailure: null,
					goal: null,
					finalCursor: { epoch: "timeline-1", sequence: 1 },
					hasMore: false,
				},
			},
		});
		const createClient = vi.fn(() => ({ read }));
		const copyText = vi.fn().mockResolvedValue(true);

		await expect(
			copyAgentTranscriptToClipboard(
				{
					agentId: "agent-1",
					providerId: "codex",
					profile: {
						schemaVersion: 1,
						kind: "structured_protocol",
						backendProfileId: "remote-a",
						interactionSessionId: "interaction-1",
					},
				},
				20,
				{ createClient, copyText },
			),
		).resolves.toBe(true);

		expect(createClient).toHaveBeenCalledWith({ profileId: "remote-a" });
		expect(copyText).toHaveBeenCalledWith(
			expect.stringContaining("## Assistant\n\ndone"),
		);
	});

	it("copies each notice of Dure's and a goal's words as dure transcript prints them", async () => {
		const notice = (kind: string, summary: string, rest: object = {}) => ({
			type: "notice",
			notice: { kind, parts: [], revision: kind, summary, ...rest },
			markdown: `The words given for ${kind}.`,
		});
		// Each kind `agent_conversation.read.v10` can carry, the newest form,
		// which the desktop asks for (`NEWER_FORMS`), and one of a later Dure.
		const notices = [
			notice("child_results", "builder reported back.", {
				parts: [{ agentId: null, name: "builder", outcome: "turn_completed" }],
			}),
			notice("remote_message", "A message from an agent on build-box.", {
				sender: { label: "an agent on build-box" },
			}),
			notice("account_move", "Moved to Codex. The agent continues.", {
				provider: "codex",
			}),
			notice("later_kind", "Something happened."),
		];
		const goal = {
			type: "goal_continuation",
			objective: "Finish the report",
			goal_revision: 2,
		};
		const typed = [...notices, goal];
		// The same rows in the v7 form, which `dure transcript` asks for.
		const untyped = [
			...notices.map(({ markdown }) => ({
				type: "message",
				role: "user",
				markdown,
			})),
			goal,
		];
		const pageOf = (bodies: readonly object[]) => ({
			type: "page",
			page: {
				binding,
				rows: bodies.map((body, index) => ({
					cursor: { epoch: "timeline-1", sequence: index + 1 },
					item: {
						itemId: `item-${index + 1}`,
						turnId: "turn-1",
						clientMessageId: `notice-${index + 1}`,
						providerMessageId: null,
						body,
						createdAtMs: index + 1,
					},
				})),
				liveText: [],
				pendingRequests: [],
				activeTurn: null,
				recovery: null,
				latestFailure: null,
				goal: null,
				queuedInputs: {
					interactionSessionId: "interaction-1",
					inputs: [],
					nextAfter: null,
				},
				finalCursor: { epoch: "timeline-1", sequence: bodies.length },
				hasMore: false,
			},
		});
		const invokeCommand = vi.fn(async () => ({
			schemaVersion: 1,
			backendId: "backend-local",
			backendGeneration: "generation-1",
			routeAuthority: testDureBackendRouteAuthority(
				"backend-local",
				"generation-1",
			),
			result: { schemaVersion: 1, read: pageOf(typed) },
		}));
		const copyText = vi.fn().mockResolvedValue(true);

		await copyAgentTranscriptToClipboard(
			{
				agentId: "agent-1",
				providerId: "codex",
				profile: {
					schemaVersion: 1,
					kind: "structured_protocol",
					backendProfileId: "local",
					interactionSessionId: "interaction-1",
				},
			},
			null,
			{
				// The app's own client, so the page passes its parser as in the app.
				createClient: (options) =>
					createDureAgentConversationClient({ ...options, invokeCommand }),
				copyText,
			},
		);

		const printed = formatAgentTranscript(
			await collectAgentTranscript({
				agentId: "agent-1",
				providerId: "codex",
				interactionSessionId: "interaction-1",
				entryLimit: null,
				readPage: async () => pageOf(untyped),
			}),
		);
		for (const { markdown } of notices) expect(printed).toContain(markdown);
		expect(printed).toContain(goal.objective);
		expect(copyText).toHaveBeenCalledExactlyOnceWith(printed);
	});

	it("copies a native pane's exact provider conversation through the same projection", async () => {
		const readProviderTranscript = vi.fn().mockResolvedValue({
			schemaVersion: 1,
			provider: "codex",
			conversationId: "conversation-1",
			historyComplete: true,
			entries: [
				{ role: "user", text: "first" },
				{ role: "agent", text: "second" },
				{ role: "user", text: "third" },
			],
		});
		const copyText = vi.fn().mockResolvedValue(true);

		await expect(
			copyProviderTranscriptToClipboard(
				{
					kind: "local",
					agentId: "agent-1",
					provider: "codex",
					conversationId: "conversation-1",
				},
				2,
				{ readProviderTranscript, copyText },
			),
		).resolves.toBe(true);

		expect(readProviderTranscript).toHaveBeenCalledWith(
			"codex",
			"conversation-1",
		);
		expect(copyText).toHaveBeenCalledWith(expect.not.stringContaining("first"));
		expect(copyText).toHaveBeenCalledWith(
			expect.stringContaining("## Assistant\n\nsecond"),
		);
	});
});
