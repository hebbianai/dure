import { afterEach, expect, it } from "vitest";
import { sayAgentRestart } from "@/lib/agents/agentRestartToast";
import { agentRestartText } from "@/lib/agents/agentUpdateText";
import { dismissToast, subscribeToast, type ToastItem } from "@/lib/toast";

let toasts: readonly ToastItem[] = [];
const stop = subscribeToast((next) => {
	toasts = next;
});
afterEach(() => {
	for (const { id } of toasts) dismissToast(id);
});

const candidate = (agentId: string) => ({
	agentId,
	sessionId: `session-${agentId}`,
	name: agentId,
	profileId: "local",
	fromVersion: "0.2.150",
	toVersion: "0.2.150",
	restart: true as const,
});

it("keeps one toast per agent, which each next word replaces", () => {
	const docs = candidate("docs");
	const unsent = {
		kind: "waiting",
		reason: "controller_input_pending",
		message: "",
	} as const;
	sayAgentRestart(docs, { kind: "ready", scheduled: false });
	sayAgentRestart(candidate("build"), { kind: "updated" });
	sayAgentRestart(docs, unsent);
	expect(toasts.map(({ text }) => text)).toEqual([
		agentRestartText(candidate("build"), { kind: "updated" }),
		agentRestartText(docs, unsent),
	]);

	const failed = { kind: "start_failed", cause: null } as const;
	sayAgentRestart(docs, failed);
	expect(toasts[toasts.length - 1]).toMatchObject({
		severity: "error",
		text: agentRestartText(docs, failed),
	});
	expect(toasts).toHaveLength(2);
	stop();
});
