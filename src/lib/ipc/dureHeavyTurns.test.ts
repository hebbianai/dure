import { describe, expect, it, vi } from "vitest";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";
import { configureHeavyTurnLimit, readHeavyTurns } from "./dureHeavyTurns";

const authority: DureBackendRouteAuthorityV1 = {
	schemaVersion: 1,
	profileId: "local",
	revision: "sha256:0000000000000000000000000000000000000000000000000000000000000001",
	backend: { id: "backend-1", generation: "gen-1" },
	target: { source: "local", hostId: "local" },
};

describe("dureHeavyTurns IPC", () => {
	it("parses heavy_turn.list into privacy-safe per-agent wait summaries", async () => {
		const invoke = vi.fn().mockResolvedValue({
			ok: true,
			routeAuthority: authority,
			result: {
				schemaVersion: 1,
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
					{
						turnId: "t-3",
						command: "pytest -q",
						enqueuedAtMs: 2_500,
						position: 2,
					},
					{
						turnId: "t-4",
						agentId: "agent-b",
						command: "TOKEN=secret pnpm test",
						enqueuedAtMs: 3_000,
						position: 3,
					},
				],
			},
		});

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

	it("returns undefined cleanly when the backend predates heavy_turn.v1", async () => {
		const invoke = vi.fn().mockResolvedValue({
			ok: false,
			code: "backend_transport_capability_missing",
			message: "missing capability",
			details: { capability: "heavy_turn.v1" },
		});
		await expect(readHeavyTurns("local", invoke)).resolves.toBeUndefined();
	});

	it("configures explicit and auto heavy-turn limits", async () => {
		const invoke = vi.fn().mockResolvedValue({
			ok: true,
			routeAuthority: authority,
			result: {
				schemaVersion: 1,
				limit: 4,
				defaultLimit: 2,
				configuredLimit: 4,
				hostBusy: false,
				loadLevel: "normal",
			},
		});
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
