// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { draftAt, draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
import { conversationKey } from "@/lib/team/teamModel";
import type { WriteFirstOutcome } from "@/lib/work/writeFirst";

const mocks = vi.hoisted(() => ({
	writeFirst: vi.fn<(...args: unknown[]) => Promise<WriteFirstOutcome>>(),
}));
vi.mock("@/lib/work/writeFirst", () => ({ writeFirst: mocks.writeFirst }));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({ directConversations: () => ({}) }));

import { WorkWriteFirst } from "@/components/work/WorkWriteFirst";

const placeholder = () => t("team.composer.placeholder", { name: "Atlas" });

async function write(words: string) {
	render(<WorkWriteFirst profile="server-1" agentId="agent-agy" name="Atlas" />);
	const box = screen.getByPlaceholderText(placeholder());
	fireEvent.change(box, { target: { value: words } });
	await act(async () => {
		fireEvent.submit(box.closest("form") as HTMLFormElement);
	});
	return box as HTMLTextAreaElement;
}

afterEach(() => {
	cleanup();
	mocks.writeFirst.mockReset();
	useComposerDrafts.setState(useComposerDrafts.getInitialState());
});

describe("the box of an agent that has not written to the person (#3111)", () => {
	it("is there before anything was said, and its first send writes to that agent on its backend", async () => {
		mocks.writeFirst.mockResolvedValue({ taken: true, conversation: conversationKey("org", "dm-new") });
		expect(await write("Hello")).toHaveProperty("value", "");
		expect(screen.getByText(t("work.conversation.nothingYet"))).toBeTruthy();
		expect(mocks.writeFirst).toHaveBeenCalledWith({}, { profile: "server-1", agentId: "agent-agy" }, "Hello");
	});

	it("keeps the words and says what to do when the backend opens nothing", async () => {
		mocks.writeFirst.mockResolvedValue({ taken: false, notice: { reason: "hosting.server_update" } });
		expect(await write("Hello")).toHaveProperty("value", "Hello");
		expect(screen.getByRole("status").textContent).toContain(t("team.notice.serverUpdate"));
	});

	it("hands the words and why to the conversation's own box once it opened and refused them", async () => {
		const here = conversationKey("org", "dm-new");
		mocks.writeFirst.mockResolvedValue({ taken: false, notice: { reason: "unavailable" }, conversation: here });
		await write("Hello");
		expect(draftAt(useComposerDrafts.getState(), draftPlace(here))).toMatchObject({
			body: "Hello",
			notice: { reason: "unavailable" },
		});
	});
});
