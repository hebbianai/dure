import { afterEach, expect, it, vi } from "vitest";
import type { TeamMessage } from "@/lib/team/teamModel";
import {
	DELIVERY_LIMIT_MENU,
	editGoesToAgent,
	followDeliveryWait,
	hasDeliveryWait,
	hasUnansweredReceipt,
} from "./deliveryWait";

afterEach(() => vi.useRealTimers());

it("counts Antigravity's limit-menu hold as a delivery wait", () => {
	const msg = (reason: string) =>
		({ notDelivered: [{ agent: "prn-a", reason }] }) as unknown as TeamMessage;
	expect(hasDeliveryWait([msg(DELIVERY_LIMIT_MENU)])).toBe(true);
	expect(hasDeliveryWait([msg("delivery.write_failed")])).toBe(false);
});

it("reads only a visible waiting page, without overlapping, and stops after release", async () => {
	vi.useFakeTimers();
	let visible = false;
	let finish: () => void = () => {};
	const read = vi.fn(() => new Promise<void>((resolve) => { finish = resolve; }));
	const stop = followDeliveryWait(read, () => visible);
	await vi.advanceTimersByTimeAsync(6_000);
	expect(read).not.toHaveBeenCalled();
	visible = true;
	await vi.advanceTimersByTimeAsync(6_000);
	expect(read).toHaveBeenCalledTimes(1);
	await vi.advanceTimersByTimeAsync(60_000);
	expect(read).toHaveBeenCalledTimes(1);
	stop();
	finish();
	await vi.advanceTimersByTimeAsync(60_000);
	expect(read).toHaveBeenCalledTimes(1);
});

it("polls only until the agent takes the retraction", () => {
	for (const retractionTaken of [false, true]) {
		const deleted = {
			id: "m", conversation: "c", seq: 1, author: "mina", body: "", mentions: [], clientId: "q", createdAtMs: 1,
			replies: 0, deletedAtMs: 2, agentDelivery: { previouslyTaken: true, retractionTaken },
		};
		expect(hasDeliveryWait([deleted])).toBe(!retractionTaken);
		expect(hasUnansweredReceipt([deleted])).toBe(!retractionTaken);
	}
});

it("only promises edits for routed messages, including temporary holds", () => {
	const message = {
		id: "m", conversation: "c", seq: 1, author: "mina", body: "Hello", mentions: [], clientId: "q", createdAtMs: 1, replies: 0,
	};
	for (const receipt of ["read", "answered"] as const) expect(editGoesToAgent({ ...message, receipt })).toBe(false);
	const routed = { ...message, agentDelivery: { previouslyTaken: false } };
	for (const reason of ["agent.step", "agent.approval", "agent.question", "delivery.waiting", DELIVERY_LIMIT_MENU]) {
		expect(editGoesToAgent({ ...routed, notDelivered: [{ agent: "ray", reason }] })).toBe(true);
	}
	for (const receipt of ["none", "waits"] as const) expect(editGoesToAgent({ ...routed, receipt })).toBe(false);
	expect(editGoesToAgent({ ...routed, notDelivered: [{ agent: "ray", reason: "delivery.failed" }] })).toBe(false);
});
