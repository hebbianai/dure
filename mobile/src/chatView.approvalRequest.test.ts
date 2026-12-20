import { expect, it, vi } from "vitest";
import { createChatView } from "./chatView";
import { queueKey } from "./chatQueue";

it("names the request its answers are for, also once another one took its place", () => {
	const controller = createChatView({
		queueKey: queueKey("hub-1", "box-1", "workspace-1", "session-1"),
		terminalEpoch: "terminal-1",
		fetch: vi.fn(async () => ({ outcome: "transcript" as const, entries: [], history_complete: true })),
		send: vi.fn(),
		copyText: vi.fn(async () => true),
		openTerminal: vi.fn(),
		fallBack: vi.fn(),
		answerApproval: vi.fn(async () => undefined),
		storage: localStorage,
		pollIntervalMs: 60_000,
	});
	const container = document.createElement("div");
	document.body.replaceChildren(container);
	controller.mount(container);
	const card = () => container.querySelector<HTMLElement>(".chat__approval");
	const ask = (attentionId: string) =>
		controller.observe({
			lifecycle: "running",
			activity: "waiting",
			attention: "approval_required",
			attentionId,
			revision: "1",
			turnCompletedCount: "1",
			approvalRequest: { toolName: "Bash", summary: "ls", choices: ["approve", "deny"], dialogName: "approve" },
		});
	ask("attention-1");
	const first = card()?.dataset.request;
	expect(first).toContain("attention-1");
	ask("attention-2");
	expect(card()?.dataset.request).toContain("attention-2");
	controller.observe({ lifecycle: "running", activity: "working", attention: "none", revision: "2", turnCompletedCount: "1" });
	expect(card()?.dataset.request).toBe("");
	controller.dispose();
});

it("says under the request why the agent asks, as its terminal does", () => {
	const controller = createChatView({
		queueKey: queueKey("hub-1", "box-1", "workspace-1", "session-1"),
		terminalEpoch: "terminal-1",
		fetch: vi.fn(async () => ({ outcome: "transcript" as const, entries: [], history_complete: true })),
		send: vi.fn(),
		copyText: vi.fn(async () => true),
		openTerminal: vi.fn(),
		fallBack: vi.fn(),
		answerApproval: vi.fn(async () => undefined),
		storage: localStorage,
		pollIntervalMs: 60_000,
	});
	const container = document.createElement("div");
	document.body.replaceChildren(container);
	controller.mount(container);
	const reason = () => container.querySelector<HTMLElement>(".chat__approval-reason");
	const ask = (attentionId: string, said?: string) =>
		controller.observe({
			lifecycle: "running",
			activity: "waiting",
			attention: "approval_required",
			attentionId,
			revision: "1",
			turnCompletedCount: "1",
			approvalRequest: {
				toolName: "Bash",
				summary: "cd build && rm -f *",
				choices: ["approve", "deny"],
				dialogName: "approve Bash: cd build && rm -f *",
				...(said ? { reason: said } : {}),
			},
		});
	ask("attention-1", "Dangerous rm operation on '*'");
	expect(reason()?.hidden).toBe(false);
	expect(reason()?.textContent).toBe("Dangerous rm operation on '*'");
	ask("attention-2");
	expect(reason()?.hidden).toBe(true);
	expect(reason()?.textContent).toBe("");
	controller.dispose();
});
