import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { expect, it, vi } from "vitest";
import { readCompaction } from "./dureCompaction";
import { agentRuntimeBackendEnvelope } from "@/test/dureAgentRuntimeFixtures";

it("an older backend contributes nothing", async () => {
	const invoke = vi.fn().mockRejectedValue({
		code: "backend_transport_capability_missing",
		message: "missing",
		details: { capability: "agent_runtime.compaction.v1" },
	});
	expect(
		await readCompaction("local", "child", undefined, invoke),
	).toBeUndefined();
});

it("uses the running backend and the person's midnight on either side of a day change", async () => {
	const envelope = agentRuntimeBackendEnvelope();
	const invoke = vi
		.fn()
		.mockResolvedValue({ ...envelope, result: { schemaVersion: 1 } });
	vi.useFakeTimers();
	try {
		for (const hour of [23, 24]) {
			const now = new Date(2026, 11, 27, hour, 0);
			vi.setSystemTime(now);
			await readCompaction(
				envelope.routeAuthority.profileId,
				"child",
				undefined,
				invoke,
			);
			expect(invoke.mock.lastCall?.[1]).toMatchObject({
				operation: "agent_runtime.compaction.v1",
				body: {
					schemaVersion: 1,
					agentId: "child",
					dayStartMs: now.setHours(0, 0, 0, 0),
				},
			});
		}
	} finally {
		vi.useRealTimers();
	}
});

it("reads and dismisses on the selected server's backend", async () => {
	const fact = {
		heldSeconds: 2701,
		figureSeconds: 2701,
		todaySeconds: 2701,
		todayCount: 1,
		showLine: false,
		episode: "one",
		untilMs: 1800000000000,
	};
	const invoke = vi.fn().mockResolvedValue({
		...agentRuntimeBackendEnvelope(),
		routeAuthority: testDureBackendRouteAuthority(
			"dure-local",
			"backend-1",
			"remote-a",
		),
		result: { schemaVersion: 1, compaction: fact },
	});
	expect(
		await readCompaction("remote-a", "remote-child", "one", invoke),
	).toEqual(fact);
	expect(invoke.mock.lastCall?.[1]).toMatchObject({
		route: { kind: "selected", profileId: "remote-a" },
		body: { agentId: "remote-child", hideEpisode: "one" },
	});
});

it("rejects a malformed sender from a newer backend", async () => {
	const invoke = vi.fn().mockResolvedValue({
		...agentRuntimeBackendEnvelope(),
		result: {
			schemaVersion: 1,
			compaction: {
				heldSeconds: 0,
				figureSeconds: 0,
				episode: "episode",
				todayCount: 0,
				todaySeconds: 0,
				showLine: false,
				untilMs: 1800000000000,
				line: "messages",
				messageCount: 52,
				senders: [{ name: {}, count: 52 }],
			},
		},
	});
	expect(
		await readCompaction("local", "agent", undefined, invoke),
	).toBeUndefined();
});
