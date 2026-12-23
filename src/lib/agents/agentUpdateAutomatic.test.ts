import { describe, expect, it } from "vitest";
import type { AgentUpdateCandidate } from "@/lib/agents/agentUpdate";
import {
	automaticAgentUpdateCandidates,
	automaticAgentUpdateSupported,
	backendSupportsStopBackgroundWork,
	SCHEDULED_WORK_HOLDS_CAPABILITY,
	STOP_BACKGROUND_WORK_CAPABILITY,
} from "@/lib/agents/agentUpdateAutomatic";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";

const candidate = (
	agentId: string,
	profileId: string,
): AgentUpdateCandidate => ({
	agentId,
	sessionId: `session-${agentId}`,
	name: agentId,
	profileId,
	fromVersion: "0.2.142",
	toVersion: "0.2.150",
});

describe("Update agents after each update", () => {
	it("takes an agent only where its backend can wait for its scheduled tasks", () => {
		const profiles = [
			testDureBackendProfile("local", "local"),
			testDureBackendProfile("build", "ssh"),
			testDureBackendProfile("old", "ssh", {
				missingCapabilities: [SCHEDULED_WORK_HOLDS_CAPABILITY],
			}),
			testDureBackendProfile("foreign", "ssh", { protocolSupported: false }),
		];

		expect(
			automaticAgentUpdateCandidates(
				[
					candidate("a", "local"),
					candidate("b", "build"),
					candidate("c", "old"),
					candidate("d", "foreign"),
					candidate("e", "unlisted"),
				],
				profiles,
				{},
			).map((one) => one.agentId),
		).toEqual(["a", "b"]);
	});

	it("keeps an agent asked to end its background work wherever it runs", () => {
		const profiles = [
			testDureBackendProfile("old", "ssh", {
				missingCapabilities: [SCHEDULED_WORK_HOLDS_CAPABILITY],
			}),
		];

		expect(
			automaticAgentUpdateCandidates(
				[candidate("asked", "old"), candidate("other", "old")],
				profiles,
				{ asked: { sessionId: "session-asked", version: "0.2.150" } },
			).map((one) => one.agentId),
		).toEqual(["asked"]);
	});

	it("turns on as this computer's backend allows, whatever a server can do", () => {
		expect(automaticAgentUpdateSupported([])).toBe(null);
		expect(
			automaticAgentUpdateSupported([
				testDureBackendProfile("local", "local"),
				testDureBackendProfile("old", "ssh", {
					missingCapabilities: [SCHEDULED_WORK_HOLDS_CAPABILITY],
				}),
			]),
		).toBe(true);
		expect(
			automaticAgentUpdateSupported([
				testDureBackendProfile("local", "local", {
					missingCapabilities: [SCHEDULED_WORK_HOLDS_CAPABILITY],
				}),
			]),
		).toBe(false);
	});

	it("checks whether a backend profile supports stopping background work on restart", () => {
		const profiles = [
			testDureBackendProfile("local", "local"),
			testDureBackendProfile("old", "ssh", {
				missingCapabilities: [STOP_BACKGROUND_WORK_CAPABILITY],
			}),
			testDureBackendProfile("foreign", "ssh", { protocolSupported: false }),
		];
		expect(backendSupportsStopBackgroundWork("local", profiles)).toBe(true);
		expect(backendSupportsStopBackgroundWork("old", profiles)).toBe(false);
		expect(backendSupportsStopBackgroundWork("foreign", profiles)).toBe(false);
		expect(backendSupportsStopBackgroundWork("missing", profiles)).toBe(false);
	});
});
