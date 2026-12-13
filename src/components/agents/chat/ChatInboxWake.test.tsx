// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TranscriptContents } from "@/components/agents/chat/AgentChatTimelineRows";
import { nativeAgentChatPage } from "@/lib/agents/chat/nativeAgentChat";
import { t } from "@/lib/i18n";
import type { InboxWakeMessageV1 } from "@/lib/ipc/inboxWakeReceipt";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const mocks = vi.hoisted(() => ({ read: vi.fn() }));

vi.mock("@/lib/interactions/inboxWakeReads", () => ({
	inboxWakeReads: { known: () => undefined, read: mocks.read },
}));
vi.mock("@/components/agents/chat/ChatMarkdown", () => ({
	ChatMarkdown: ({ markdown }: { markdown: string }) => <div>{markdown}</div>,
}));

const reference = "02cd4ff143f1";
const prompt = `Dure inbox message: ${reference}`;

const message = (
	id: string,
	overrides: Partial<InboxWakeMessageV1> = {},
): InboxWakeMessageV1 => ({
	interactionId: id,
	kind: "message",
	agentId: "agent-lead",
	title: "[dure send · from lead]",
	text: `${id} is merged.\nThe details of ${id}.`,
	recordedAtMs: 1,
	...overrides,
});

function wakePage(messages: number, wakeReference = reference) {
	return nativeAgentChatPage({
		source: {
			kind: "local",
			agentId: "agent-worker",
			provider: "claude",
			conversationId: "conversation-1",
		},
		transcript: {
			schemaVersion: 1,
			provider: "claude",
			conversationId: "conversation-1",
			historyComplete: true,
			entries: [
				{
					role: "user",
					text: prompt,
					origin: { kind: "inbox_wake", reference: wakeReference, messages },
				},
			],
		},
		terminalEpoch: "epoch-1",
		working: false,
	});
}

function showWake(messages: number) {
	return render(
		<TranscriptContents
			page={wakePage(messages)}
			loadingOlder={false}
			onLoadOlder={async () => {}}
		/>,
	);
}

/** jsdom opens a disclosure without telling it. */
function open(details: HTMLDetailsElement | null | undefined) {
	if (!details) throw new Error("expected a disclosure");
	details.open = true;
	fireEvent(details, new Event("toggle"));
}

const row = () => document.querySelector("[data-inbox-wake]");

describe("an inbox wake in the conversation", () => {
	beforeEach(() => {
		// jsdom has no layout; expose a visible viewport to the real virtualizer.
		vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
			function (this: HTMLElement) {
				return this.hasAttribute("data-index") ? 32 : 600;
			},
		);
		useStore.setState({
			agents: [agentFixture({ id: "agent-lead", name: "roadmap-1422" })],
		});
	});
	afterEach(() => {
		cleanup();
		vi.restoreAllMocks();
		mocks.read.mockReset();
	});

	it("names who wrote and the title, and opens onto the message", async () => {
		mocks.read.mockResolvedValue({ messages: [message("#1573")], total: 1 });
		showWake(1);
		await screen.findByText("#1573 is merged.");
		expect(mocks.read).toHaveBeenCalledWith("local", {
			reference,
			messages: 1,
		});
		expect(row()?.textContent).toContain(
			t("agents.chat.inbox.from", { sender: "roadmap-1422" }),
		);
		expect(document.body.textContent).not.toContain(reference);
		expect(document.querySelector("article")).toBeNull();
		expect(document.body.textContent).not.toContain("The details of #1573.");

		open(row()?.querySelector("details"));
		expect(row()?.textContent).toContain("The details of #1573.");
		expect(row()?.textContent?.split("#1573 is merged.")).toHaveLength(2);
	});

	it("says only that a message arrived when the backend cannot name it", async () => {
		mocks.read.mockResolvedValue(undefined);
		showWake(1);
		await vi.waitFor(() => expect(mocks.read).toHaveBeenCalled());
		expect(row()?.textContent).toBe(t("agents.chat.inbox.message"));
		expect(row()?.querySelector("details")).toBeNull();
		expect(document.body.textContent).not.toContain(prompt);
	});

	it("never shows another wake's message in a row the timeline reuses", async () => {
		let answer: (receipt: unknown) => void = () => {};
		mocks.read
			.mockResolvedValueOnce({ messages: [message("#1")], total: 1 })
			.mockReturnValueOnce(new Promise((resolve) => (answer = resolve)));
		const view = showWake(1);
		await screen.findByText("#1 is merged.");
		view.rerender(
			<TranscriptContents
				page={wakePage(1, "ba9876543210")}
				loadingOlder={false}
				onLoadOlder={async () => {}}
			/>,
		);
		expect(row()?.textContent).toBe(t("agents.chat.inbox.message"));
		answer({ messages: [message("#2")], total: 1 });
		await screen.findByText("#2 is merged.");
	});

	it("counts a digest and opens onto each message, then what else was unread", async () => {
		mocks.read.mockResolvedValue({
			messages: [message("#1"), message("#2", { agentId: undefined })],
			total: 2,
		});
		showWake(5);
		expect(row()?.textContent).toBe(t("agents.chat.inbox.digest", { n: 5 }));
		await vi.waitFor(() =>
			expect(row()?.querySelector("details")).not.toBeNull(),
		);
		open(row()?.querySelector("details"));
		expect(screen.getByText("#1 is merged.")).toBeTruthy();
		expect(screen.getByText("#2 is merged.")).toBeTruthy();
		for (const item of row()?.querySelectorAll("li details") ?? []) {
			open(item as HTMLDetailsElement);
		}
		expect(screen.getByText("The details of #1.")).toBeTruthy();
		expect(screen.getAllByText("#1 is merged.")).toHaveLength(1);
		expect(
			screen.getByText(t("agents.chat.inbox.more.other", { n: 3 })),
		).toBeTruthy();
	});
});
