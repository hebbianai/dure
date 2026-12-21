import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentApprovalRequest } from "@/lib/agents/approvalRequest";
import { queueKey } from "./chatQueue";
import { type ChatController, createChatView } from "./chatView";
import { t } from "./i18n";
import { NEW_CARD_HOLD_MS } from "./requestPress";

const answers = { choices: ["approve", "deny"], dialogName: "approve" } as const;
let controller: ChatController | undefined;
let chats = 0;

/** The chat's card for an agent that waits on `request`. */
function asking(request: AgentApprovalRequest) {
	chats += 1;
	const openTerminal = vi.fn();
	const answerApproval = vi.fn(async () => undefined);
	controller?.dispose();
	controller = createChatView({
		queueKey: queueKey("hub-1", "box-1", "workspace-1", `unshown-${chats}`),
		terminalEpoch: "terminal-1",
		fetch: vi.fn(async () => ({ outcome: "transcript" as const, entries: [], history_complete: true })),
		send: vi.fn(),
		copyText: vi.fn(async () => true),
		openLink: vi.fn(),
		openTerminal,
		fallBack: vi.fn(),
		answerApproval,
		storage: localStorage,
		pollIntervalMs: 60_000,
	});
	const container = document.createElement("div");
	document.body.replaceChildren(container);
	controller.mount(container);
	controller.observe({
		lifecycle: "running",
		activity: "waiting",
		attention: "approval_required",
		attentionId: "attention-3",
		revision: "1",
		turnCompletedCount: "1",
		approvalRequest: request,
	});
	const buttons = () =>
		[...container.querySelectorAll<HTMLButtonElement>(".chat__approval button")];
	return { buttons, openTerminal, answerApproval };
}

afterEach(() => {
	controller?.dispose();
	controller = undefined;
	vi.useRealTimers();
});

describe("what the chat's approval card does not show", () => {
	it("says so on one line before the answers, which is the way to the terminal", () => {
		vi.useFakeTimers();
		for (const [toolName, summary, key] of [
			["Write", "/tmp/a.ts", "chat.approval.unshown.file_change"],
			["WebFetch", "https://example.com", "chat.approval.unshown.other"],
		]) {
			const { buttons, openTerminal, answerApproval } = asking({ toolName, summary, ...answers });
			// The line stands for Open the terminal: one way there, not two.
			expect(buttons().map((button) => button.textContent)).toEqual([
				t(key),
				t("chat.approval.deny"),
				t("chat.approval.approve"),
			]);
			// The answers are held while the card is new; the line answers nothing.
			const [line, deny, allow] = buttons();
			expect([line.disabled, deny.disabled, allow.disabled]).toEqual([false, true, true]);
			line.click();
			expect(openTerminal).toHaveBeenCalledOnce();
			expect(answerApproval).not.toHaveBeenCalled();
			vi.advanceTimersByTime(NEW_CARD_HOLD_MS);
			buttons()[2].click();
			expect(answerApproval).toHaveBeenCalledWith("attention-3", "approve", "terminal-1", { scope: "once", partial: true });
		}
	});

	it("is as before for the whole request and for one answered in the terminal", () => {
		const whole = asking({ toolName: "Bash", summary: "npm test", ...answers, whole: true });
		expect(whole.buttons().map((button) => button.textContent)).toEqual([
			t("chat.openTerminal"),
			t("chat.approval.deny"),
			t("chat.approval.approve"),
		]);
		const elsewhere = asking({ toolName: "Write", summary: "/tmp/a.ts", choices: [] });
		expect(elsewhere.buttons().map((button) => button.textContent)).toEqual([t("chat.openTerminal")]);
	});
});
