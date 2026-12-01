import { describe, expect, it, vi } from "vitest";
import {
	type DureAgentRuntimeChangeEventV1,
	subscribeDureAgentRuntimeChanges,
} from "@/lib/ipc/dureAgentRuntimeChanges";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

function envelope(result: Record<string, unknown> = { schemaVersion: 1 }) {
	return {
		schemaVersion: 1,
		backendId: "backend-local",
		backendGeneration: "generation-1",
		routeAuthority: testDureBackendRouteAuthority(
			"backend-local",
			"generation-1",
		),
		result,
	};
}

function event(body: Record<string, unknown>) {
	return {
		schemaVersion: 1,
		kind: "event",
		subscriptionId: "agent-runtime-changes-1",
		backendId: "backend-local",
		backendGeneration: "generation-1",
		event: {
			schemaVersion: 1,
			topic: "agent_runtime.changes",
			subscriptionRequestId: "request-1",
			...body,
		},
	};
}

describe("subscribeDureAgentRuntimeChanges", () => {
	it("opens the feed on the profile's selected backend and reads changes and resyncs", async () => {
		const channel = { onmessage: (_message: unknown) => {} };
		const invokeCommand = vi.fn(async (command: string) => {
			if (command === "dure_backend_subscribe") {
				// A change that arrives before the opening answer waits for it.
				channel.onmessage(event({ agentIds: ["agent-1"] }));
				return envelope();
			}
			if (command === "dure_backend_unsubscribe") return true;
			throw new Error(command);
		});
		const events: DureAgentRuntimeChangeEventV1[] = [];
		const subscription = await subscribeDureAgentRuntimeChanges(
			"local",
			(next) => events.push(next),
			{
				invokeCommand,
				channelFactory: () => channel,
				subscriptionId: () => "agent-runtime-changes-1",
			},
		);
		expect(invokeCommand).toHaveBeenCalledWith("dure_backend_subscribe", {
			route: { kind: "selected", profileId: "local" },
			subscriptionId: "agent-runtime-changes-1",
			operation: "agent_runtime.changes.subscribe",
			body: { schemaVersion: 1 },
			channel,
		});
		expect(events).toEqual([{ kind: "changed", agentIds: ["agent-1"] }]);

		channel.onmessage(event({ resync: true }));
		channel.onmessage(event({ agentIds: [] }));
		expect(events.slice(1)).toEqual([
			{ kind: "resync" },
			{ kind: "changed", agentIds: [] },
		]);
		// A malformed event ends the subscription's trust.
		for (const malformed of [
			{ agentIds: [""] },
			{ agentIds: "agent-1" },
			{ resync: false },
			{ resync: true, agentIds: ["agent-1"] },
			{},
		]) {
			channel.onmessage(event(malformed));
		}
		expect(events.slice(3).map((next) => next.kind)).toEqual([
			"error",
			"error",
			"error",
			"error",
			"error",
		]);

		await subscription?.close();
		expect(invokeCommand).toHaveBeenLastCalledWith("dure_backend_unsubscribe", {
			subscriptionId: "agent-runtime-changes-1",
		});
		channel.onmessage(event({ resync: true }));
		expect(events).toHaveLength(8);
	});

	it("answers null for a backend that predates the feed", async () => {
		const invokeCommand = vi.fn(async () => {
			throw {
				code: "backend_transport_capability_missing",
				message: "missing",
				details: { capability: "agent_runtime.changes.v1" },
			};
		});
		const onEvent = vi.fn();
		await expect(
			subscribeDureAgentRuntimeChanges("local", onEvent, {
				invokeCommand,
				channelFactory: () => ({ onmessage: () => {} }),
			}),
		).resolves.toBeNull();
		expect(onEvent).not.toHaveBeenCalled();
	});

	it("refuses a malformed opening and releases the subscription", async () => {
		const invokeCommand = vi.fn(async (command: string) =>
			command === "dure_backend_subscribe"
				? envelope({ schemaVersion: 2 })
				: true,
		);
		await expect(
			subscribeDureAgentRuntimeChanges("local", () => {}, {
				invokeCommand,
				channelFactory: () => ({ onmessage: () => {} }),
				subscriptionId: () => "agent-runtime-changes-1",
			}),
		).rejects.toMatchObject({ code: "agent_runtime_changes_response_invalid" });
		expect(invokeCommand).toHaveBeenLastCalledWith("dure_backend_unsubscribe", {
			subscriptionId: "agent-runtime-changes-1",
		});
	});
});
