import { afterEach, expect, it } from "vitest";
import { sayRestartAnswered, sayRestartAsked } from "@/lib/agents/agentRestartToast";
import { agentRestartText } from "@/lib/agents/agentUpdateText";
import { dismissToast, subscribeToast, type ToastItem } from "@/lib/toast";

let toasts: readonly ToastItem[] = [];
subscribeToast((next) => {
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

const texts = () => toasts.map(({ text }) => text);
const READY = { kind: "ready", scheduled: false } as const;
const waits = (reason: "agent_working" | "controller_input_pending") =>
	({ kind: "waiting", reason, message: "" }) as const;

it("keeps one toast per agent, which each next word replaces", () => {
	const docs = candidate("docs");
	const build = candidate("build");
	const failed = { kind: "refused", message: "" } as const;
	sayRestartAsked(docs, READY);
	sayRestartAnswered(build, failed);
	sayRestartAnswered(docs, waits("controller_input_pending"));
	expect(texts()).toEqual([
		agentRestartText(build, failed),
		agentRestartText(docs, waits("controller_input_pending")),
	]);

	// An error stays until dismissed, so a retry replaces it too.
	sayRestartAnswered(docs, failed);
	expect(toasts[toasts.length - 1]?.severity).toBe("error");
	sayRestartAsked(docs, READY);
	sayRestartAnswered(docs, { kind: "updated" });
	expect(texts()).toEqual([
		agentRestartText(build, failed),
		agentRestartText(docs, { kind: "updated" }),
	]);
});

it("doesn't repeat what the person heard, and says what a stopped update hid", () => {
	const docs = candidate("docs");
	sayRestartAsked(docs, waits("agent_working"));
	const [first] = toasts;
	sayRestartAnswered(docs, waits("agent_working"));
	expect(toasts).toEqual([first]);

	sayRestartAsked(docs, waits("agent_working"), "Build");
	expect(texts()).toEqual([
		agentRestartText(docs, waits("agent_working"), "Build"),
	]);
	sayRestartAnswered(docs, waits("agent_working"));
	expect(texts()).toEqual([agentRestartText(docs, waits("agent_working"))]);
});
