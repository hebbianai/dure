import { describe, expect, it, vi } from "vitest";
import { testDureBackendProfile, testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { createWorkLevelsClient } from "./dureWorkLevels";

const local = testDureBackendRouteAuthority("backend-a", "generation-a");
const server = testDureBackendRouteAuthority("backend-b", "generation-b", "server-b");
const profile = (authority: typeof local) =>
	testDureBackendProfile(authority.profileId, authority.target.source, { storesWorkLevels: true });

function response(authority: typeof local, revision = 4, conflict = false) {
	return {
		schemaVersion: 1,
		backendId: authority.backend.id,
		backendGeneration: authority.backend.generation,
		routeAuthority: authority,
		result: {
			schemaVersion: 1,
			conflict,
			document: {
				schemaVersion: 1,
				revision,
				levelRevisions: { hard: revision, medium: 2, easy: 0 },
				levels: {
					hard: [{ providerId: "future", model: authority.profileId,
						effort: { kind: "later", params: [1, 2] }, extra: true }],
				},
			},
		},
	};
}

describe("saved work choices on the execution backend", () => {
	it("keeps different lists at equal revisions separate and never sends a stale edit", async () => {
		const invoke = vi.fn().mockResolvedValueOnce(response(local)).mockResolvedValueOnce(response(server))
			.mockResolvedValueOnce(response(server, 5, true));
		const client = createWorkLevelsClient(invoke);
		const first = await client.read(profile(local), local);
		const second = await client.read(profile(server), server);
		expect(first?.levels.hard?.[0].model).toBe("local");
		expect(second?.levels.hard?.[0].model).toBe("server-b");
		expect(await client.edit(first!, "easy", { kind: "reset" })).toBeUndefined();
		const stale = await client.edit(second!, "medium", { kind: "set", choices: [] });
		expect(invoke).toHaveBeenCalledTimes(3);
		expect(invoke).toHaveBeenLastCalledWith("dure_backend_request", {
			route: { kind: "exact", authority: server },
			operation: "work_levels.put",
			body: { schemaVersion: 1, expectedRevision: 4, level: "medium", change: { kind: "set", choices: [] } },
		});
		expect(stale).toMatchObject({ conflict: true, snapshot: { revision: 5, routeAuthority: server } });
		expect(stale?.snapshot.levels.hard).toEqual(second?.levels.hard);
	});

	it("drops late replies after switching away and back and does not replay an edit", async () => {
		let finish!: (value: unknown) => void;
		const delayed = new Promise<unknown>((resolve) => { finish = resolve; });
		const invoke = vi.fn().mockReturnValueOnce(delayed)
			.mockResolvedValueOnce(response(server)).mockResolvedValueOnce(response(local, 6))
			.mockRejectedValueOnce(new Error("answer lost"));
		const client = createWorkLevelsClient(invoke);
		const pending = client.read(profile(local), local);
		await client.read(profile(server), server);
		const current = await client.read(profile(local), local);
		finish(response(local));
		expect(await pending).toBeUndefined();
		await expect(client.edit(current!, "hard", { kind: "reset" })).rejects.toThrow();
		expect(await client.edit(current!, "hard", { kind: "reset" })).toBeUndefined();
		expect(invoke).toHaveBeenCalledTimes(4);
	});

	it("does not display an invalid document or treat a bad write reply as success", async () => {
		const invalid = response(local);
		invalid.result.schemaVersion = 2;
		const invoke = vi.fn().mockResolvedValueOnce(invalid).mockResolvedValueOnce(response(local))
			.mockResolvedValueOnce(response(local, 7));
		const client = createWorkLevelsClient(invoke);
		const failure = { code: "backend_transport_malformed_response" };
		await expect(client.read(profile(local), local)).rejects.toMatchObject(failure);
		const current = await client.read(profile(local), local);
		await expect(client.edit(current!, "easy", { kind: "reset" })).rejects.toMatchObject(failure);
		expect(invoke).toHaveBeenCalledTimes(3);
	});

	it("refuses an incompatible or unconfirmed route and never tries another computer", async () => {
		const invoke = vi.fn().mockResolvedValue(response(local));
		const client = createWorkLevelsClient(invoke);
		for (const invalid of [profile(local), { ...profile(server), protocolSupported: false },
			{ ...profile(server), storesWorkLevels: undefined }]) {
			await expect(client.read(invalid, server)).rejects.toMatchObject({ code: "backend_capability_required" });
		}
		expect(invoke).not.toHaveBeenCalled();
		await expect(client.read(profile(server), server)).rejects.toMatchObject({ code: "backend_transport_authority_changed" });
		expect(invoke).toHaveBeenCalledOnce();
	});
});
