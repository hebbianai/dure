// @vitest-environment jsdom

import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useNativeAgentChatState } from "@/components/agents/useNativeAgentChatState";
import type { NativeAgentChatPendingPrompt } from "@/lib/agents/chat/nativeAgentChat";
import type { NativeAgentRequestAnswer } from "@/lib/agents/chat/nativeAgentPendingRequest";
import { nativeTranscriptReads } from "@/lib/agents/chat/nativeTranscriptReads";
import { readProviderConversationTranscript } from "@/lib/ipc/conversations";

vi.mock("@/lib/ipc/conversations", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/conversations")>()),
	readProviderConversationTranscript: vi.fn(),
}));

// The agent works: nothing here releases a sent prompt by itself.
const rest = { idle: false, turnCompletedCount: "1" };
const prompt: NativeAgentChatPendingPrompt = {
	text: "Ship it",
	draft: { text: "Ship it", attachments: [] },
	sentAtMs: 1,
	saidBefore: null,
	turnCompletedCountBefore: "1",
};
/** A surface that shows the conversation of `owner`: a pane, a Work column,
 * the quick message box's composer. */
const surface = (owner: string) =>
	renderHook(({ ownerKey }) => useNativeAgentChatState(ownerKey, rest), { initialProps: { ownerKey: owner } });

afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

describe("useNativeAgentChatState", () => {
	it("shows every surface of one conversation what one of them sent, is sending, or failed to send", () => {
		const pane = surface("owner");
		const work = surface("owner");
		const other = surface("another");

		act(() => pane.result.current.setSending(true));
		expect(work.result.current.sending).toBe(true);
		act(() => {
			pane.result.current.setPending([prompt]);
			pane.result.current.setSendError({ code: "hmux_agent_prompt_refused", atMs: 2 });
			pane.result.current.setSending(undefined);
		});
		expect(work.result.current).toMatchObject({
			sending: false,
			pending: [prompt],
			livePending: [prompt],
			sendError: { code: "hmux_agent_prompt_refused", atMs: 2 },
		});
		// Another conversation's surface has none of it.
		expect(other.result.current).toMatchObject({ sending: false, pending: [] });
		expect(other.result.current.sendError).toBeUndefined();

		// The surface that sent goes: the one that stays still waits for it.
		pane.unmount();
		expect(work.result.current.pending).toEqual([prompt]);
	});

	it("tells the surface that stays how a send ended, once the one that sent it has gone", () => {
		const pane = surface("owner");
		const box = surface("owner");
		const { setSending, setPending } = box.result.current;
		act(() => setSending(true));
		expect(pane.result.current.sending).toBe(true);
		// The box closed while its send was on its way.
		box.unmount();
		expect(pane.result.current.sending).toBe(true);
		act(() => {
			setPending([prompt]);
			setSending(undefined);
		});
		expect(pane.result.current).toMatchObject({ sending: false, pending: [prompt] });
	});

	it("releases a queued prompt by the rest the first surface saw, not by a later surface's coming", () => {
		vi.useFakeTimers();
		vi.setSystemTime(1_000);
		const atRest = { idle: true, turnCompletedCount: "1" };
		const shows = () =>
			renderHook(({ rest }) => useNativeAgentChatState("owner", rest), { initialProps: { rest: atRest } });
		const pane = shows();
		// Queued into a turn the Host has not shown this window yet: sent after
		// the rest the pane saw begin, which says nothing of it.
		const queued = { ...prompt, sentAtMs: 2_000, whileWorking: true };
		vi.setSystemTime(2_000);
		act(() => pane.result.current.setPending([queued]));
		expect(pane.result.current.pending).toEqual([queued]);
		// The box's composer, or a Work column, shows the conversation later:
		// it joins that rest, and its own coming releases nothing.
		vi.setSystemTime(3_000);
		const later = shows();
		expect(later.result.current.pending).toEqual([queued]);
		expect(pane.result.current.pending).toEqual([queued]);
		// The turn it was queued into came and went: the rest after it does.
		pane.rerender({ rest });
		later.rerender({ rest });
		expect(pane.result.current.pending).toEqual([queued]);
		vi.setSystemTime(4_000);
		pane.rerender({ rest: atRest });
		later.rerender({ rest: atRest });
		expect(later.result.current.pending).toMatchObject([{ text: "Ship it", released: true }]);
		expect(pane.result.current.pending).toEqual(later.result.current.pending);
	});

	it("has the conversation read again after a turn that was cancelled while the pane showed the terminal", async () => {
		const read = vi.mocked(readProviderConversationTranscript);
		const answer = (text: string) => ({
			schemaVersion: 1 as const,
			provider: "claude",
			conversationId: "conversation-1",
			historyComplete: true,
			finalResponse: null,
			entries: [{ role: "agent" as const, text }],
			size: { textBytes: text.length, toolBytes: 0 },
		});
		read.mockResolvedValueOnce(answer("before")).mockResolvedValue(answer("after"));
		const atRest = { idle: true, turnCompletedCount: "1" };
		const pane = renderHook(({ rest }) => useNativeAgentChatState("cancelled", rest), {
			initialProps: { rest: atRest },
		});
		// What the Conversation view asks for each time it is shown.
		const showConversation = () =>
			act(async () =>
				nativeTranscriptReads.readAt("cancelled", {
					source: { provider: "claude", conversationId: "conversation-1" },
					cursor: "idle at 1",
					turnCompletedCount: "1",
				}),
			);
		await showConversation();
		expect(pane.result.current.snapshot?.transcript.entries[0]?.text).toBe("before");

		// The terminal is shown: a turn starts and is cancelled, and the
		// Host's count of completed turns stays.
		pane.rerender({ rest });
		pane.rerender({ rest: atRest });
		await showConversation();
		expect(pane.result.current.snapshot?.transcript.entries[0]?.text).toBe("after");

		// Another surface that comes while the agent works reads nothing anew.
		pane.rerender({ rest });
		await showConversation();
		expect(read).toHaveBeenCalledTimes(3);
		renderHook(() => useNativeAgentChatState("cancelled", rest));
		await showConversation();
		expect(read).toHaveBeenCalledTimes(3);
	});

	it("keeps each surface's own answer to a request", () => {
		const pane = surface("owner");
		const work = surface("owner");
		const answer: NativeAgentRequestAnswer = { attentionId: "attention-1", state: "sending" };
		act(() => pane.result.current.setRequestAnswer(answer));
		expect(pane.result.current.requestAnswer).toBe(answer);
		expect(work.result.current.requestAnswer).toBeUndefined();
	});

	it("starts a restarted agent's conversation empty, and drops a late write of the one before", () => {
		// The owner key names one terminal generation.
		const pane = surface("owner epoch-1");
		act(() => pane.result.current.setPending([prompt]));
		const { setSending, setPending } = pane.result.current;

		pane.rerender({ ownerKey: "owner epoch-2" });
		expect(pane.result.current).toMatchObject({ sending: false, pending: [] });
		// A send of the generation before answers late.
		act(() => {
			setSending(true);
			setPending([prompt]);
		});
		expect(pane.result.current).toMatchObject({ sending: false, pending: [] });

		// Its key again is a new owner: it starts empty too, and the first
		// one's late write is not its own.
		pane.rerender({ ownerKey: "owner epoch-1" });
		expect(pane.result.current).toMatchObject({ sending: false, pending: [] });
		act(() => setPending([prompt]));
		expect(pane.result.current.pending).toEqual([]);
	});

	it("forgets what was sent once no surface shows the conversation", () => {
		const pane = surface("owner");
		act(() => pane.result.current.setPending([prompt]));
		pane.unmount();
		expect(surface("owner").result.current.pending).toEqual([]);
	});
});
