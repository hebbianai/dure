// @vitest-environment jsdom

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { NativeAgentChatState } from "@/components/agents/useNativeAgentChatState";
import type { AgentApprovalRequest } from "@/lib/agents/approvalRequest";
import { t } from "@/lib/i18n";
import { managedAgentFixture } from "@/test/agentFixtures";
import { NativeAgentChatComposer } from "./NativeAgentChatComposer";

vi.mock("@/components/agents/useNativeAgentInputWhileWorking", () => ({
	useNativeAgentInputWhileWorking: () => "idle_only",
}));
vi.mock("@/lib/ipc/dureAgentNativeInput", () => ({
	sendNativeAgentPrompt: vi.fn(),
	answerNativeAgentApproval: vi.fn(),
}));

const answers = {
	choices: ["approve", "deny"],
	dialogName: "approve",
} as const;
const UNSHOWN = {
	fileChange: "agents.nativeChat.approval.unshown.file_change",
	other: "agents.nativeChat.approval.unshown.other",
};

/** The composer of an agent that waits on `approvalRequest`. */
function asking(approvalRequest: AgentApprovalRequest) {
	const chat = {
		ownerKey: "owner",
		pending: [],
		livePending: [],
		setPending: vi.fn(),
		setSendError: vi.fn(),
		sending: false,
		setSending: vi.fn(),
		setApprovalAnswer: vi.fn(),
	} as Partial<NativeAgentChatState> as NativeAgentChatState;
	return render(
		<NativeAgentChatComposer
			agent={managedAgentFixture()}
			runtime={{
				terminalEpoch: "epoch-one",
				revision: "1",
				observedThroughOutputSeq: "1",
				source: "provider_event",
				lifecycle: "running",
				activity: "waiting",
				attention: "approval_required",
				attentionId: "attention-7",
				approvalRequest,
				turnCompletedCount: "1",
			}}
			state="blocked"
			chat={chat}
			onContinueInTerminal={() => {}}
		/>,
	);
}

const answerButtons = () =>
	(["deny", "allow"] as const).map((name) =>
		screen.getByRole("button", { name: t(`agents.chat.${name}`) }),
	);

describe("what an approval card does not show", () => {
	afterEach(() => cleanup());

	it.each([
		["a file's change", "Write", "/tmp/a.ts", UNSHOWN.fileChange],
		["what a page is read for", "WebFetch", "https://example.com", UNSHOWN.other],
	])("says %s is in the terminal, on the way to the answers", (_, toolName, summary, key) => {
		asking({ toolName, summary, ...answers });
		const line = screen.getByText(t(key));
		for (const button of answerButtons()) {
			expect(
				line.compareDocumentPosition(button) &
					Node.DOCUMENT_POSITION_FOLLOWING,
			).toBeTruthy();
		}
		// Plain words: the way to the terminal stands under the card already.
		expect(line.closest("button")).toBeNull();
		expect(
			screen.getAllByRole("button", {
				name: t("agents.finalResponse.continueInTerminal"),
			}),
		).toHaveLength(1);
	});

	it("says nothing more on a card that shows the whole request, or that leads to the terminal", () => {
		const shown = () =>
			Object.values(UNSHOWN).filter((key) => screen.queryByText(t(key)));
		asking({ toolName: "Bash", summary: "npm test", ...answers, whole: true });
		expect(answerButtons()).toHaveLength(2);
		expect(shown()).toEqual([]);
		cleanup();

		asking({ toolName: "Write", summary: "/tmp/a.ts", choices: [] });
		expect(
			screen.getByText(t("agents.nativeChat.approval.inTerminal")),
		).toBeTruthy();
		expect(shown()).toEqual([]);
	});
});
