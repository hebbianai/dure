import { describe, expect, it, vi } from "vitest";
import { createDureOrchestrationTransport } from "@/lib/ipc/dureOrchestration";
import { inboxWakeReceipt } from "@/lib/ipc/inboxWakeReceipt";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const message = {
	interactionId: "message.1",
	kind: "message",
	agentId: "agent-lead",
	title: "[dure send · from lead]",
	text: "#1573 is merged.",
	recordedAtMs: 1_000,
};
const receipt = {
	schemaVersion: 1,
	reference: "02cd4ff143f1",
	total: 2,
	messages: [message],
};

describe("an inbox wake's receipt", () => {
	it("is read through the orchestration call for the wake's reference", async () => {
		const route = testDureBackendRouteAuthority("dure-local", "generation-1");
		const invokeCommand = vi.fn(async () => ({
			schemaVersion: 1,
			backendId: "dure-local",
			backendGeneration: "generation-1",
			routeAuthority: route,
			result: {
				schemaVersion: 1,
				apiVersion: "dure.orchestration/v1",
				method: "interaction.wake.inspect",
				receipt,
			},
		}));
		const transport = createDureOrchestrationTransport({ invokeCommand });
		const answer = await transport.inspectWake(route, "02cd4ff143f1");
		expect(answer.receipt).toEqual({ messages: [message], total: 2 });
		expect(JSON.stringify(invokeCommand.mock.calls[0])).toContain(
			'"reference":"02cd4ff143f1"',
		);
	});

	it("reads an agent on another backend beside the label, and shows by the label one it can't read", () => {
		const remote = {
			profileId: "build-box",
			agentId: "agent-remote-1",
			name: "claude-3",
		};
		const from = (sent: unknown) =>
			inboxWakeReceipt(
				{
					...receipt,
					messages: [
						{
							...message,
							agentId: undefined,
							label: "an agent on build-box",
							remote: sent,
							framed: true,
						},
					],
				},
				receipt.reference,
			)?.messages[0];
		expect(from(remote)).toMatchObject({ remote, framed: true });
		for (const unreadable of [
			{ ...remote, agentId: "" },
			{ ...remote, name: 3 },
			{ ...remote, profileId: "p".repeat(161) },
		]) {
			const shown = from(unreadable);
			expect(shown?.label).toBe("an agent on build-box");
			expect(shown?.remote).toBeUndefined();
		}
	});

	it("is refused when it is malformed or answers another wake", () => {
		expect(inboxWakeReceipt(receipt, "02cd4ff143f1")?.total).toBe(2);
		expect(inboxWakeReceipt(receipt, "ffffffffffff")).toBeUndefined();
		for (const broken of [
			{ ...receipt, total: 0 },
			{ ...receipt, messages: [{ ...message, kind: "event" }] },
			{ ...receipt, messages: [{ ...message, agentId: 7 }] },
			{ ...receipt, messages: "none" },
		]) {
			expect(inboxWakeReceipt(broken, "02cd4ff143f1")).toBeUndefined();
		}
	});
});
