import { describe, expect, it, vi } from "vitest";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { selectedDureBackendRoute } from "@/lib/ipc/dureBackendRoute";
import {
	clientLinkRunsUnsupported,
	readRecordedRuns,
} from "@/lib/ipc/dureClientLinkRuns";
import { agentRuntimeBackendEnvelope } from "@/test/dureAgentRuntimeFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const envelope = {
	...agentRuntimeBackendEnvelope(),
	routeAuthority: testDureBackendRouteAuthority("dure-local", "backend-1"),
};
const answer = (result: unknown) => ({ ...envelope, result });
const run = (childAgentId: string) => ({
	profileId: "build-box",
	childAgentId,
	parentAgentId: "lead-here",
});

describe("readRecordedRuns", () => {
	it("asks this computer's own backend about these child agents", async () => {
		const invokeCommand = vi
			.fn()
			.mockResolvedValue(answer({ schemaVersion: 1, runs: [run("worker-1")] }));
		await expect(
			readRecordedRuns(["worker-1", "worker-2"], invokeCommand),
		).resolves.toEqual([run("worker-1")]);
		expect(invokeCommand.mock.calls[0][1]).toMatchObject({
			route: selectedDureBackendRoute("local"),
			operation: "client_link.runs",
			body: { schemaVersion: 1, agentIds: ["worker-1", "worker-2"] },
		});
	});

	it("takes nothing but recorded Runs of the children it asked about", async () => {
		for (const runs of [
			[run("worker-not-asked")],
			[{ ...run("worker-1"), name: "the person" }],
			[{ profileId: "build-box", childAgentId: "worker-1" }],
		]) {
			const invokeCommand = vi
				.fn()
				.mockResolvedValue(answer({ schemaVersion: 1, runs }));
			await expect(
				readRecordedRuns(["worker-1"], invokeCommand),
			).rejects.toMatchObject({ code: "client_link_runs_response_invalid" });
		}
	});
});

describe("clientLinkRunsUnsupported", () => {
	it("knows a backend of this computer that keeps no such record", () => {
		const transport = (code: string, details?: Record<string, unknown>) =>
			new DureBackendRequestError(code, "", { kind: "transport" }, details);
		expect(
			clientLinkRunsUnsupported(
				transport("backend_transport_capability_missing", {
					capability: "client_link.v1",
				}),
			),
		).toBe(true);
		expect(
			clientLinkRunsUnsupported(transport("backend_operation_unsupported")),
		).toBe(true);
		expect(
			clientLinkRunsUnsupported(transport("backend_transport_unreachable")),
		).toBe(false);
	});
});
