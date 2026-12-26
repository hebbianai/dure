// @vitest-environment jsdom

import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useWorkChatComposerInputs } from "@/components/work/useWorkChatComposerInputs";
import {
	CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
	CHAT_ATTACHMENTS_UNAVAILABLE,
} from "@/lib/agents/chat/chatAttachmentTarget";
import { managedAgentFixture } from "@/test/agentFixtures";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";

const mocks = vi.hoisted(() => ({ offered: vi.fn() }));

vi.mock("@/components/work/useWorkLaunchSelection", async () => {
	const { agentLaunchSelectionFixture } = await import(
		"@/test/agentLaunchSelectionFixture"
	);
	const launch = agentLaunchSelectionFixture({ loaded: true, model: "opus" });
	return {
		useWorkLaunchSelection: (_agent: unknown, enabled: boolean) => {
			mocks.offered(enabled);
			return { launch: enabled ? launch : undefined, busy: false };
		},
	};
});

function inputs(
	change: (
		page: NonNullable<ReturnType<typeof chatComposerSessionFixture>["page"]>,
	) => void = () => {},
	provider: "claude" | "antigravity" = "claude",
) {
	const session = chatComposerSessionFixture(provider);
	change(session.page!);
	return renderHook(() =>
		useWorkChatComposerInputs(managedAgentFixture({ provider }), session),
	).result.current;
}

afterEach(() => {
	cleanup();
	mocks.offered.mockReset();
});

describe("useWorkChatComposerInputs", () => {
	it("gives a conversation on this computer its files' place and its agent's pills", () => {
		const { cloud, remote, disabled, attachmentTarget, launchSelection } =
			inputs();

		expect(cloud).toBeFalsy();
		expect(remote).toBeUndefined();
		expect(disabled).toBe(false);
		expect(attachmentTarget).toEqual(CHAT_ATTACHMENTS_ON_THIS_COMPUTER);
		expect(launchSelection?.presentation.model).toBe("opus");
	});

	it("gives a cloud conversation no files' place and no pills", () => {
		const { cloud, disabled, attachmentTarget, launchSelection } = inputs(
			(page) => {
				page.place = { kind: "cloud" };
				page.binding.providerConversationRef = "thread-1";
			},
		);

		expect(cloud).toMatchObject({ name: "Claude Cloud" });
		expect(disabled).toBe(false);
		expect(attachmentTarget).toBe(CHAT_ATTACHMENTS_UNAVAILABLE);
		expect(launchSelection).toBeUndefined();
		expect(mocks.offered).toHaveBeenLastCalledWith(false);
	});

	it("closes the composer of a cloud conversation whose thread is lost", () => {
		expect(
			inputs((page) => {
				page.place = { kind: "cloud" };
			}).disabled,
		).toBe(true);
	});

	it("keeps the composer open while the cloud conversation's turn runs", () => {
		expect(
			inputs((page) => {
				page.place = { kind: "cloud" };
				page.activeTurn = { turnId: "turn-1", clientMessageId: "message-1" };
			}).disabled,
		).toBe(false);
	});

	it("keeps the composer open for a remote session, which keeps its own thread", () => {
		const { remote, disabled } = inputs((page) => {
			page.place = { kind: "cloud" };
		}, "antigravity");

		expect(remote).toMatchObject({ provider: "antigravity" });
		expect(disabled).toBe(false);
	});
});
