import { describe, expect, it, vi } from "vitest";
import {
	ACCOUNT_USAGE_BY_AGENT_CAPABILITY,
	ACCOUNT_USAGE_BY_AGENT_COMPARE_CAPABILITY,
	ACCOUNT_USAGE_BY_AGENT_MODELS_CAPABILITY,
	ACCOUNT_USAGE_BY_AGENT_OPERATION,
} from "../../../cli/lib/contracts/account-usage-by-agent.mjs";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { readAccountUsageByAgent } from "./dureAccountUsageByAgent";
import { DureBackendRequestError } from "./dureBackend";

function envelope(result: Record<string, unknown>, profileId = "local") {
	return {
		schemaVersion: 1,
		backendId: `backend-${profileId}`,
		backendGeneration: `${profileId}-v1`,
		routeAuthority: testDureBackendRouteAuthority(
			`backend-${profileId}`,
			`${profileId}-v1`,
			profileId,
		),
		result,
	};
}

function refused(code: string, details?: Record<string, unknown>) {
	return { code, message: code, ...(details ? { details } : {}) };
}

const HOUR = 3_600_000;
const TO = 1_767_312_000_000;
const FROM = TO - 24 * HOUR;
const PREV_TO = FROM - 1;
const PREV_FROM = FROM - (TO - FROM);

function sampleRow(overrides: Record<string, unknown> = {}) {
	return {
		providerId: "claude",
		accountId: "acc-alpha",
		agentId: "agent-0123456789abcdef",
		agentName: "Finch",
		calls: 4,
		input: 48,
		cached: 4,
		cacheWrite: 4,
		output: 4,
		firstAtMs: FROM + 1000,
		lastAtMs: TO - 1000,
		uncertain: false,
		breakdown: {
			itself: { calls: 1, input: 16, cached: 1, cacheWrite: 1, output: 2 },
			forks: { calls: 3, input: 32, cached: 3, cacheWrite: 3, output: 2 },
			unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
		},
		...overrides,
	};
}

function sampleAgent(overrides: Record<string, unknown> = {}) {
	return {
		agentId: "agent-0123456789abcdef",
		agentName: "Finch",
		loginCount: 2,
		uncertain: false,
		models: [
			{
				providerId: "claude",
				model: "model-alpha",
				modelTokens: 60,
				calls: 4,
				input: 48,
				cached: 4,
				cacheWrite: 4,
				output: 4,
				breakdown: {
					itself: { calls: 1, input: 16, cached: 1, cacheWrite: 1, output: 2 },
					forks: { calls: 3, input: 32, cached: 3, cacheWrite: 3, output: 2 },
					unknown: { calls: 0, input: 0, cached: 0, cacheWrite: 0, output: 0 },
				},
			},
		],
		...overrides,
	};
}

describe("readAccountUsageByAgent", () => {
	it("reads current and previous windows with agents and rows in one backend request", async () => {
		const invokeCommand = vi.fn().mockResolvedValue(
			envelope({
				schemaVersion: 1,
				fromMs: FROM,
				toMs: TO,
				complete: true,
				resumable: false,
				rows: [sampleRow()],
				agents: [sampleAgent()],
				previous: {
					fromMs: PREV_FROM,
					toMs: PREV_TO,
					complete: false,
					resumable: false,
					rows: [],
					agents: [],
				},
			}),
		);

		const result = await readAccountUsageByAgent({
			profileId: "local",
			hours: 24,
			invokeCommand,
		});

		expect(invokeCommand).toHaveBeenCalledTimes(1);
		expect(invokeCommand).toHaveBeenCalledWith("dure_backend_request", {
			route: { kind: "selected", profileId: "local" },
			operation: ACCOUNT_USAGE_BY_AGENT_OPERATION,
			body: { schemaVersion: 1, hours: 24, compare: true },
		});
		expect(result.kind).toBe("ready");
		if (result.kind !== "ready") return;
		expect(result.compareSupported).toBe(true);
		expect(result.modelsSupported).toBe(true);
		expect(result.snapshot.complete).toBe(true);
		expect(result.snapshot.previous?.complete).toBe(false);
		expect(result.snapshot.agents).toHaveLength(1);
	});

	it("returns unsupported when the backend predates account_usage.by_agent.v1", async () => {
		const invokeCommand = vi.fn().mockRejectedValue(
			refused("backend_transport_capability_missing", {
				capability: ACCOUNT_USAGE_BY_AGENT_CAPABILITY,
			}),
		);

		const result = await readAccountUsageByAgent({
			profileId: "older",
			hours: 24,
			invokeCommand,
		});

		expect(result).toEqual({ kind: "unsupported" });
		expect(invokeCommand).toHaveBeenCalledTimes(1);
	});

	it("falls back once without compare when compare.v1 is missing", async () => {
		const rowWithoutBreakdown = sampleRow();
		delete (rowWithoutBreakdown as { breakdown?: unknown }).breakdown;
		const invokeCommand = vi
			.fn()
			.mockRejectedValueOnce(
				refused("backend_transport_capability_missing", {
					capability: ACCOUNT_USAGE_BY_AGENT_COMPARE_CAPABILITY,
				}),
			)
			.mockResolvedValueOnce(
				envelope({
					schemaVersion: 1,
					fromMs: FROM,
					toMs: TO,
					complete: true,
					resumable: false,
					rows: [rowWithoutBreakdown],
				}),
			);

		const result = await readAccountUsageByAgent({
			profileId: "local",
			hours: 24,
			invokeCommand,
		});

		expect(invokeCommand).toHaveBeenCalledTimes(2);
		expect(invokeCommand).toHaveBeenNthCalledWith(1, "dure_backend_request", {
			route: { kind: "selected", profileId: "local" },
			operation: ACCOUNT_USAGE_BY_AGENT_OPERATION,
			body: { schemaVersion: 1, hours: 24, compare: true },
		});
		expect(invokeCommand).toHaveBeenNthCalledWith(2, "dure_backend_request", {
			route: { kind: "selected", profileId: "local" },
			operation: ACCOUNT_USAGE_BY_AGENT_OPERATION,
			body: { schemaVersion: 1, hours: 24 },
		});
		expect(result.kind).toBe("ready");
		if (result.kind !== "ready") return;
		expect(result.compareSupported).toBe(false);
		expect(result.modelsSupported).toBe(false);
		expect(result.snapshot.previous).toBeUndefined();
	});

	it("keeps compare and breakdown when models.v1 is absent from the host", async () => {
		const invokeCommand = vi.fn().mockResolvedValue(
			envelope({
				schemaVersion: 1,
				fromMs: FROM,
				toMs: TO,
				complete: true,
				resumable: false,
				rows: [sampleRow()],
				previous: {
					fromMs: PREV_FROM,
					toMs: PREV_TO,
					complete: true,
					resumable: false,
					rows: [sampleRow({ firstAtMs: PREV_FROM + 1000, lastAtMs: PREV_TO - 1000 })],
				},
			}),
		);

		const result = await readAccountUsageByAgent({
			profileId: "local",
			hours: 24,
			invokeCommand,
		});

		expect(invokeCommand).toHaveBeenCalledTimes(1);
		expect(result.kind).toBe("ready");
		if (result.kind !== "ready") return;
		expect(result.compareSupported).toBe(true);
		expect(result.modelsSupported).toBe(false);
		expect(result.snapshot.agents).toBeUndefined();
		expect(result.snapshot.previous?.rows).toHaveLength(1);
	});

	it("does not downgrade compare on a regular transport or backend failure", async () => {
		for (const error of [
			refused("backend_transport_timeout"),
			refused("backend_transport_unavailable"),
			refused("account_usage_read_failed"),
			refused("backend_transport_capability_missing", {
				capability: ACCOUNT_USAGE_BY_AGENT_MODELS_CAPABILITY,
			}),
		]) {
			const invokeCommand = vi.fn().mockRejectedValue(error);
			await expect(
				readAccountUsageByAgent({
					profileId: "local",
					hours: 24,
					invokeCommand,
				}),
			).rejects.toBeInstanceOf(DureBackendRequestError);
			expect(invokeCommand).toHaveBeenCalledTimes(1);
		}
	});

	it("continues boundedly while resumable and retains best partial snapshot on timeout", async () => {
		const sleep = vi.fn().mockResolvedValue(undefined);
		const invokeCommand = vi
			.fn()
			.mockResolvedValueOnce(
				envelope({
					schemaVersion: 1,
					fromMs: FROM,
					toMs: TO,
					complete: false,
					resumable: true,
					rows: [sampleRow()],
					agents: [sampleAgent()],
					previous: {
						fromMs: PREV_FROM,
						toMs: PREV_TO,
						complete: false,
						resumable: true,
						rows: [],
						agents: [],
					},
				}),
			)
			.mockRejectedValueOnce(refused("backend_transport_timeout"));

		const result = await readAccountUsageByAgent({
			profileId: "local",
			hours: 24,
			invokeCommand,
			sleep,
			maxResumeAttempts: 3,
		});

		expect(invokeCommand).toHaveBeenCalledTimes(2);
		expect(sleep).toHaveBeenCalledTimes(1);
		expect(result.kind).toBe("ready");
		if (result.kind !== "ready") return;
		expect(result.snapshot.complete).toBe(false);
		expect(result.snapshot.resumable).toBe(true);
		expect(result.snapshot.rows).toHaveLength(1);
	});

	it("rejects malformed payloads whose breakdown or model totals do not balance", async () => {
		const badRow = sampleRow({
			calls: 99,
		});
		const invokeCommand = vi.fn().mockResolvedValue(
			envelope({
				schemaVersion: 1,
				fromMs: FROM,
				toMs: TO,
				complete: true,
				resumable: false,
				rows: [badRow],
			}),
		);

		await expect(
			readAccountUsageByAgent({
				profileId: "local",
				hours: 24,
				invokeCommand,
			}),
		).rejects.toMatchObject({
			code: "account_usage_by_agent_response_invalid",
		});
	});
});
