import { describe, expect, it, vi } from "vitest";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { configureHeavyTurnLimit, readHeavyTurns } from "./dureHeavyTurns";

const authority = testDureBackendRouteAuthority("local", "gen-1", "local");

function envelope(result: Record<string, unknown>) {
	return {
		schemaVersion: 1,
		backendId: "local",
		backendGeneration: "gen-1",
		routeAuthority: authority,
		result: { schemaVersion: 1, ...result },
	};
}

describe("dureHeavyTurns IPC", () => {
	it("reads privacy-safe waitingByAgent summaries and ignores raw command fields", async () => {
		const invoke = vi.fn().mockResolvedValue(
			envelope({
				limit: 2,
				defaultLimit: 2,
				configuredLimit: null,
				hostBusy: false,
				loadLevel: "normal",
				running: [{ turnId: "t-1", command: "cargo build --token=runsecret", enqueuedAtMs: 1_000 }],
				waiting: [
					{
						turnId: "t-2",
						agentId: "agent-a",
						command: "/Users/me/.cargo/bin/cargo test --password=mysecret",
						cwd: "/private/project",
						enqueuedAtMs: 2_000,
						position: 1,
					},
				],
				waitingByAgent: {
					"agent-a": { program: "cargo", ahead: 1, sinceMs: 2_000 },
					"agent-b": { program: "TOKEN=secret", ahead: 3, sinceMs: 3_000 },
					"agent-bad": { ahead: 0, sinceMs: 4_000 },
				},
			}),
		);

		const snapshot = await readHeavyTurns("local", invoke);
		expect(snapshot).toEqual({
			limit: 2,
			defaultLimit: 2,
			configuredLimit: null,
			hostBusy: false,
			loadLevel: "normal",
			routeAuthority: authority,
			waitingByAgent: {
				"agent-a": { program: "cargo", ahead: 1, sinceMs: 2_000 },
				"agent-b": { ahead: 3, sinceMs: 3_000 },
			},
		});
		expect(JSON.stringify(snapshot)).not.toContain("mysecret");
		expect(JSON.stringify(snapshot)).not.toContain("runsecret");
		expect(JSON.stringify(snapshot)).not.toContain("/private/project");
	});

	it("returns an empty waitingByAgent map when an older backend omits waitingByAgent", async () => {
		const invoke = vi.fn().mockResolvedValue(
			envelope({
				limit: 2,
				defaultLimit: 2,
				configuredLimit: null,
				hostBusy: false,
				loadLevel: "normal",
			}),
		);
		const snapshot = await readHeavyTurns("local", invoke);
		expect(snapshot?.waitingByAgent).toEqual({});
	});

	it("returns undefined cleanly when the backend predates heavy_turn.v1", async () => {
		const invoke = vi.fn().mockRejectedValue({
			code: "backend_transport_profile_capability_missing",
			message: "missing capability",
			details: { capability: "heavy_turn.v1" },
		});
		await expect(readHeavyTurns("local", invoke)).resolves.toBeUndefined();
	});

	it("configures explicit and auto heavy-turn limits", async () => {
		const invoke = vi.fn().mockResolvedValue(
			envelope({
				limit: 4,
				defaultLimit: 2,
				configuredLimit: 4,
				hostBusy: false,
				loadLevel: "normal",
			}),
		);
		const updated = await configureHeavyTurnLimit("local", 4, authority, invoke);
		expect(updated).toMatchObject({ limit: 4, defaultLimit: 2, configuredLimit: 4 });
		expect(invoke).toHaveBeenCalledWith(
			"dure_backend_request",
			expect.objectContaining({
				operation: "heavy_turn.configure",
				body: { schemaVersion: 1, limit: 4 },
			}),
		);
	});
});
