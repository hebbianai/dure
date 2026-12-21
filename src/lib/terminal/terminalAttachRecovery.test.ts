import { describe, expect, it, vi } from "vitest";
import {
	terminalReconnectAction,
	terminalReconnectRecovery,
} from "@/lib/terminal/terminalAttachRecovery";

describe("a pane's Reconnect", () => {
	it("attaches again when its pane has no session to start", () => {
		const reattach = vi.fn(async () => "reattached");
		expect(terminalReconnectAction(undefined, reattach)).toBe(reattach);
		expect(terminalReconnectAction({}, reattach)).toBe(reattach);
	});

	it("starts a session that was never created instead of attaching again", async () => {
		const reattach = vi.fn(async () => "reattached");
		const startSession = vi.fn(async () => true);

		await expect(
			terminalReconnectAction({ startSession }, reattach)(),
		).resolves.toEqual({ state: "started" });
		expect(startSession).toHaveBeenCalledOnce();
		expect(reattach).not.toHaveBeenCalled();
	});

	it("attaches again when there was nothing to start", async () => {
		const reattach = vi.fn(async () => "reattached");
		const startSession = vi.fn(async () => false);

		await expect(
			terminalReconnectAction({ startSession }, reattach)(),
		).resolves.toBe("reattached");
		expect(startSession.mock.invocationCallOrder[0]).toBeLessThan(
			reattach.mock.invocationCallOrder[0] ?? 0,
		);
	});

	it("reports a failed start without attaching again", async () => {
		const reattach = vi.fn(async () => "reattached");
		const missingCli = new Error("claude is not installed on the Host");

		await expect(
			terminalReconnectAction(
				{ startSession: () => Promise.reject(missingCli) },
				reattach,
			)(),
		).rejects.toBe(missingCli);
		expect(reattach).not.toHaveBeenCalled();
	});

	it("preserves startSession on the reconnect recovery contract", () => {
		const startSession = vi.fn(async () => true);
		const reattach = vi.fn(async () => "reattached");
		const reconnect = terminalReconnectRecovery(
			{
				intent: "start_fresh",
				ownerKey: "agent-1",
				context: "agent=agent-1",
				resume: reattach,
				startSession,
			},
			"att-1",
			"session=s1",
			reattach,
		);
		expect(reconnect.intent).toBe("reconnect");
		expect(reconnect.startSession).toBe(startSession);
	});
});
