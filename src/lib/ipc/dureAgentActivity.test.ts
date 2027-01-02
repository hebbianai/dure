import { describe, expect, it, vi } from "vitest";
import {
	type DureAgentActivityEventV1,
	parseDureAgentActivityV1,
	subscribeDureAgentActivity,
} from "@/lib/ipc/dureAgentActivity";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const wire = (patch: Record<string, unknown> = {}) => ({
	agentId: "agent-1",
	interactionSessionId: "interaction-1",
	lifecycle: "running",
	activity: "waiting",
	attention: "approval_required",
	attentionId: "permission-1",
	timelineEpoch: "timeline-1",
	turnCompletedSequence: "12",
	...patch,
});

function envelope(agents: unknown[]) {
	return {
		schemaVersion: 1,
		backendId: "backend-local",
		backendGeneration: "generation-1",
		routeAuthority: testDureBackendRouteAuthority(
			"backend-local",
			"generation-1",
		),
		result: { schemaVersion: 1, agents },
	};
}

function event(body: Record<string, unknown>) {
	return {
		schemaVersion: 1,
		kind: "event",
		subscriptionId: "agent-activity-1",
		backendId: "backend-local",
		backendGeneration: "generation-1",
		event: {
			schemaVersion: 1,
			topic: "agent_conversation.activity",
			subscriptionRequestId: "request-1",
			...body,
		},
	};
}

describe("parseDureAgentActivityV1", () => {
	it("keeps the compaction clock for a running chat between turns", () => {
		const manual = wire({ activity: "waiting", attention: "none", attentionId: undefined, compactingSinceUnixMs: 123 });
		expect(parseDureAgentActivityV1(manual)?.compactingSinceUnixMs).toBe(123);
	});

	it("reads a working compaction clock, ignores it during attention and accepts the older form", () => {
		const live = wire({ activity: "working", attention: "none", attentionId: undefined });
		expect(parseDureAgentActivityV1(live)?.compactingSinceUnixMs).toBeUndefined();
		expect(parseDureAgentActivityV1({ ...live, compactingSinceUnixMs: 123 })?.compactingSinceUnixMs).toBe(123);
		expect(parseDureAgentActivityV1(wire({ compactingSinceUnixMs: 123 }))?.compactingSinceUnixMs).toBeUndefined();
	});

	it("keeps quiet time only during an uninterrupted foreground Chat turn", () => {
		const live = wire({ activity: "working", attention: "none", attentionId: undefined, quietSinceUnixMs: 123 });
		expect(parseDureAgentActivityV1(live)?.quietSinceUnixMs).toBe(123);
		for (const change of [{ activity: "waiting" }, { lifecycle: "exited" }, { attention: "error" },
			{ compactingSinceUnixMs: 456 }, { quietSinceUnixMs: "bad" }, { quietSinceUnixMs: 0 }]) {
			expect(parseDureAgentActivityV1({ ...live, ...change })?.quietSinceUnixMs).toBeUndefined();
		}
	});

	it("accepts the backend's reading and refuses anything else", () => {
		expect(parseDureAgentActivityV1(wire())).toEqual(wire());
		const { attentionId: _, ...withoutId } = wire({ attention: "none" });
		expect(parseDureAgentActivityV1(withoutId)).toEqual(withoutId);
		for (const invalid of [
			wire({ lifecycle: "stopped" }),
			wire({ activity: "idle" }),
			wire({ attention: "blocked" }),
			wire({ turnCompletedSequence: "012" }),
			wire({ turnCompletedSequence: 12 }),
			wire({ agentId: "" }),
			wire({ extra: true }),
		]) {
			expect(parseDureAgentActivityV1(invalid)).toBeUndefined();
		}
	});

	it("reads when the request began, and keeps the record without a readable time (#4149)", () => {
		const since = wire({ attentionSinceUnixMs: 1_700_000_000_000 });
		expect(parseDureAgentActivityV1(since)).toEqual(since);
		for (const attentionSinceUnixMs of ["1700000000000", 1.5, null]) {
			expect(parseDureAgentActivityV1(wire({ attentionSinceUnixMs }))).toEqual(
				wire(),
			);
		}
	});

	it("reads why the turn failed, only beside an error, and drops what it can't read (#4550)", () => {
		const error = { attention: "error", attentionId: "failed-1" };
		const read = (turnFailure: unknown, patch: object = error) =>
			parseDureAgentActivityV1(wire({ ...patch, turnFailure }));
		expect(read({ reason: "usage_limit" })?.turnFailure).toEqual({ reason: "usage_limit" });
		expect(read({ reason: "provider_error", error: "overloaded", status: 529 })?.turnFailure).toEqual({
			reason: "provider_error",
			cause: { error: "overloaded", status: 529, words: null, requiredRuntimeVersion: null },
		});
		expect(read({ reason: "provider_error", requiredRuntimeVersion: "2.1.400" })?.turnFailure?.cause?.requiredRuntimeVersion).toBe("2.1.400");
		// A class that isn't a plain token says nothing, and neither do other fields.
		expect(read({ reason: "provider_error", error: "See /private/path", status: "529", words: "Overloaded" })?.turnFailure).toEqual({
			reason: "provider_error",
		});
		for (const unknown of [null, "usage_limit", {}, { reason: "future_reason" }, { reason: 7 }]) {
			expect(read(unknown), JSON.stringify(unknown)).toEqual(wire(error));
		}
		expect(read({ reason: "usage_limit" }, {})).toEqual(wire());
	});

	it("reads what a prompt waiting on a person waits on (#3475)", () => {
		const login = {
			kind: "login",
			code: "managed_provider_credential_unavailable",
			check: "credential_overlay_unwritable",
		};
		expect(parseDureAgentActivityV1(wire({ wait: login }))).toEqual(
			wire({ wait: login }),
		);
		// A kind this app doesn't know yet is still a wait; its readers
		// decide what it says.
		expect(
			parseDureAgentActivityV1(wire({ wait: { kind: "future_kind" } })),
		).toEqual(wire({ wait: { kind: "future_kind" } }));
	});

	it("drops a wait it can't read and keeps the record", () => {
		const record = wire();
		for (const wait of [
			null,
			"login",
			["login"],
			{},
			{ kind: "Login" },
			{ kind: "log-in" },
			{ kind: "" },
			{ kind: "a".repeat(129) },
			{ kind: 7 },
			{ code: "managed_provider_credential_stale" },
		]) {
			expect(
				parseDureAgentActivityV1(wire({ wait })),
				JSON.stringify(wait),
			).toEqual(record);
		}
		// A code or check that isn't a plain token is left out, and so is
		// anything else inside the wait; the kind stays.
		expect(
			parseDureAgentActivityV1(
				wire({
					wait: {
						kind: "login",
						code: "Managed Provider",
						check: 7,
						detail: "/Users/someone/.codex",
					},
				}),
			),
		).toEqual(wire({ wait: { kind: "login" } }));
		expect(
			parseDureAgentActivityV1(
				wire({ wait: { kind: "resume", code: "a".repeat(129) } }),
			),
		).toEqual(wire({ wait: { kind: "resume" } }));
	});
});

describe("subscribeDureAgentActivity", () => {
	it("opens the tier on the profile's selected backend and applies events after its snapshot", async () => {
		const channel = { onmessage: (_message: unknown) => {} };
		const invokeCommand = vi.fn(async (command: string) => {
			if (command === "dure_backend_subscribe") {
				// An update that arrives before the snapshot is answered waits
				// for it.
				channel.onmessage(
					event({ changes: [wire({ attention: "none", attentionId: undefined })], removed: [] }),
				);
				return envelope([wire()]);
			}
			if (command === "dure_backend_unsubscribe") return true;
			throw new Error(command);
		});
		const events: DureAgentActivityEventV1[] = [];
		const subscription = await subscribeDureAgentActivity(
			"ssh-build",
			(next) => events.push(next),
			{
				invokeCommand,
				channelFactory: () => channel,
				subscriptionId: () => "agent-activity-1",
			},
		);
		expect(invokeCommand).toHaveBeenCalledWith("dure_backend_subscribe", {
			route: { kind: "selected", profileId: "ssh-build" },
			subscriptionId: "agent-activity-1",
			operation: "agent_conversation.activity.subscribe",
			body: { schemaVersion: 1 },
			channel,
		});
		expect(events.map((next) => next.kind)).toEqual(["snapshot", "changes"]);
		expect(events[0]).toEqual({ kind: "snapshot", agents: [wire()] });

		channel.onmessage(event({ changes: [], removed: ["agent-1"] }));
		channel.onmessage(event({ agents: [] }));
		expect(events.slice(2)).toEqual([
			{ kind: "changes", changes: [], removed: ["agent-1"] },
			{ kind: "snapshot", agents: [] },
		]);
		// A malformed event or a terminal error ends the subscription's trust.
		channel.onmessage(event({ agents: [wire({ lifecycle: "gone" })] }));
		channel.onmessage({
			schemaVersion: 1,
			kind: "error",
			subscriptionId: "agent-activity-1",
			error: { code: "backend_unreachable", message: "gone" },
		});
		expect(events.slice(4).map((next) => next.kind)).toEqual(["error", "error"]);

		await subscription?.close();
		expect(invokeCommand).toHaveBeenLastCalledWith("dure_backend_unsubscribe", {
			subscriptionId: "agent-activity-1",
		});
		channel.onmessage(event({ agents: [] }));
		expect(events).toHaveLength(6);
	});

	it("keeps a snapshot and its changes whose wait it can't read (#3475)", async () => {
		const channel = { onmessage: (_message: unknown) => {} };
		const invokeCommand = vi.fn(async (command: string) =>
			command === "dure_backend_subscribe"
				? envelope([wire({ attention: "error", wait: { kind: 7 } })])
				: true,
		);
		const events: DureAgentActivityEventV1[] = [];
		await subscribeDureAgentActivity("local", (next) => events.push(next), {
			invokeCommand,
			channelFactory: () => channel,
			subscriptionId: () => "agent-activity-1",
		});
		channel.onmessage(
			event({
				changes: [wire({ attention: "error", wait: "resume" })],
				removed: [],
			}),
		);
		expect(events).toEqual([
			{ kind: "snapshot", agents: [wire({ attention: "error" })] },
			{ kind: "changes", changes: [wire({ attention: "error" })], removed: [] },
		]);
	});

	it("answers null for a backend that predates the tier", async () => {
		const invokeCommand = vi.fn(async () => {
			throw {
				code: "backend_transport_capability_missing",
				message: "missing",
				details: { capability: "agent_conversation.activity.v1" },
			};
		});
		const onEvent = vi.fn();
		await expect(
			subscribeDureAgentActivity("local", onEvent, {
				invokeCommand,
				channelFactory: () => ({ onmessage: () => {} }),
			}),
		).resolves.toBeNull();
		expect(onEvent).not.toHaveBeenCalled();
	});

	it("refuses a malformed snapshot and releases the subscription", async () => {
		const invokeCommand = vi.fn(async (command: string) =>
			command === "dure_backend_subscribe"
				? envelope([wire({ lifecycle: "gone" })])
				: true,
		);
		await expect(
			subscribeDureAgentActivity("local", () => {}, {
				invokeCommand,
				channelFactory: () => ({ onmessage: () => {} }),
				subscriptionId: () => "agent-activity-1",
			}),
		).rejects.toMatchObject({ code: "agent_activity_response_invalid" });
		expect(invokeCommand).toHaveBeenLastCalledWith("dure_backend_unsubscribe", {
			subscriptionId: "agent-activity-1",
		});
	});
});
