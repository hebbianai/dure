import { describe, expect, it, vi } from "vitest";
import { testDureBackendProfile, testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { CatalogLogin, WorkLevelCatalog } from "@/lib/agents/workLevelSuggestions";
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
		client.suggestions(second!, [answered(confirmed)], ["claude"]);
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

const available: WorkLevelCatalog = {
	state: "ready",
	levels: {
		hard: [{ providerId: "claude", model: "opaque", effort: { kind: "fixed", value: "high" } }],
		medium: [{ providerId: "claude", model: "opaque", effort: { kind: "fixed", value: "medium" } }],
		easy: [],
	},
};
function recovery(providerId: string, referenceId: string, credentialGeneration: string, signedIn: boolean | null) {
	return {
		routeAuthority: server, providerId,
		profiles: [{ schemaVersion: 1 as const, providerId, referenceId, credentialGeneration }],
		logins: new Map([[credentialGeneration, { signedIn, usage: null }]]),
	};
}
const confirmed: CatalogLogin = {
	routeAuthority: server, providerId: "claude",
	referenceId: "login-a", credentialGeneration: "generation-a", current: true,
	recovery: recovery("claude", "login-a", "generation-a", true),
};
const answered = (login: CatalogLogin, observed = login) => ({
	login, result: { state: "answered" as const, observed, workLevels: available },
});

describe("the first edit on a server", () => {
	it.each([
		{ name: "no reads", reads: [], pending: ["claude", "codex"] },
		{ name: "one missing service", reads: [answered(confirmed)], pending: ["codex"] },
	])("holds the first edit with $name even with consent", async ({ reads, pending }) => {
		const invoke = vi.fn().mockResolvedValue(response(server));
		const client = createWorkLevelsClient(invoke);
		const snapshot = (await client.read(profile(server), server))!;
		const result = client.suggestions(snapshot, reads, ["claude", "codex"]);
		expect(result).toMatchObject({ complete: false, pending });
		const change = { kind: "set" as const, choices: result!.suggestions.medium };
		expect(await client.edit(snapshot, "medium", change)).toBeUndefined();
		expect(await client.edit(snapshot, "medium", change, result)).toBeUndefined();
		expect(invoke).toHaveBeenCalledOnce();
	});

	it("invalidates previous suggestions while the target provider list is unknown", async () => {
		const invoke = vi.fn().mockResolvedValue(response(server));
		const client = createWorkLevelsClient(invoke);
		const snapshot = (await client.read(profile(server), server))!;
		const reads = [answered(confirmed)];
		const previous = client.suggestions(snapshot, reads, ["claude"]);
		expect(previous?.complete).toBe(true);
		expect(client.suggestions(snapshot, reads, [])).toBeUndefined();
		expect(await client.edit(snapshot, "medium", { kind: "set", choices: [] }, previous)).toBeUndefined();
		expect(invoke).toHaveBeenCalledOnce();
	});

	it("requires current sign-in for this computer, account and reading, even after a default switch", async () => {
		const invoke = vi.fn().mockResolvedValue(response(server));
		const client = createWorkLevelsClient(invoke);
		const snapshot = (await client.read(profile(server), server))!;
		const other = { ...confirmed, referenceId: "login-b", credentialGeneration: "generation-b",
			recovery: recovery("claude", "login-b", "generation-b", true) };
		const own = { ...confirmed, referenceId: null, credentialGeneration: null };
		for (const read of [
			answered({ ...confirmed, routeAuthority: local }), answered(other, confirmed),
			answered({ ...confirmed, current: false }), answered({ ...own }, own),
			answered({ ...confirmed, recovery: other.recovery }),
			answered({ ...confirmed, recovery: { ...confirmed.recovery!, routeAuthority: local } }),
			answered({ ...confirmed, recovery: recovery("claude", "login-a", "generation-a", null) }),
			answered({ ...own, localIdentity: { providerId: "claude", status: "authenticated" } }),
		]) {
			const joined = client.suggestions(snapshot, [read], ["claude"]);
			expect(joined?.suggestions.hard).toEqual([]);
			expect(joined?.unconfirmed).toEqual(["claude"]);
		}
		const good = client.suggestions(snapshot, [answered(confirmed), answered(other)], ["claude"]);
		expect(good?.complete).toBe(true);
		expect(good?.suggestions).toEqual(available.levels);
	});

	it("matches a current local identity by service and folder without overriding a sign-out", async () => {
		const client = createWorkLevelsClient(vi.fn().mockResolvedValue(response(local)));
		const snapshot = (await client.read(profile(local), local))!;
		const own: CatalogLogin = { routeAuthority: local, providerId: "claude", current: true,
			referenceId: null, credentialGeneration: null,
			localIdentity: { providerId: "claude", status: "authenticated" } };
		const login: CatalogLogin = { ...confirmed, routeAuthority: local, directory: "claude-a",
			localIdentity: { providerId: "claude", status: "authenticated", directory: "claude-a" },
			recovery: { ...recovery("claude", "login-a", "generation-a", null), routeAuthority: local } };
		for (const candidate of [own, login]) {
			expect(client.suggestions(snapshot, [answered(candidate)], ["claude"])?.suggestions.hard).toHaveLength(1);
		}
		const signedOut = { ...login, recovery: {
			...recovery("claude", "login-a", "generation-a", false), routeAuthority: local,
		} };
		for (const candidate of [signedOut, { ...login, directory: "claude-b" },
			{ ...own, localIdentity: login.localIdentity }, { ...own, localIdentity: undefined },
			{ ...own, localIdentity: { providerId: "codex", status: "authenticated" as const } }]) {
			expect(client.suggestions(snapshot, [answered(candidate)], ["claude"])?.suggestions.hard).toHaveLength(0);
		}
	});

	it("leaves defaults unset on cancel and permits only an explicit edit of a settled partial result", async () => {
		const invoke = vi.fn().mockResolvedValueOnce(response(server)).mockResolvedValueOnce(response(server, 5));
		const client = createWorkLevelsClient(invoke);
		const snapshot = (await client.read(profile(server), server))!;
		const missing = { ...confirmed, providerId: "codex",
			recovery: recovery("codex", "login-a", "generation-a", null) };
		const change = { kind: "set" as const, choices: available.levels.medium };
		expect(await client.edit(snapshot, "medium", change)).toBeUndefined();
		const waiting = client.suggestions(snapshot, [
			answered(confirmed), { login: { ...missing, current: false }, result: { state: "pending" } },
		], ["claude", "codex"]);
		expect(waiting?.pending).toEqual(["codex"]);
		expect(await client.edit(snapshot, "medium", change, waiting)).toBeUndefined();
		const settled = client.suggestions(snapshot, [answered(confirmed), answered(missing)], ["claude", "codex"]);
		expect(settled?.unconfirmed).toEqual(["codex"]);
		expect(settled?.failed).toEqual([]);
		expect(settled?.suggestions.hard).toHaveLength(1);
		expect(await client.edit(snapshot, "medium", change)).toBeUndefined();
		expect(snapshot.levels.medium).toBeUndefined();
		expect(invoke).toHaveBeenCalledOnce();
		const changed = client.suggestions(snapshot, [answered(confirmed), answered(missing),
			{ login: { ...confirmed, providerId: "antigravity" }, result: { state: "failed" } }],
			["claude", "codex", "antigravity"]);
		expect(changed?.failed).toEqual(["antigravity"]);
		expect(changed?.unconfirmed).toEqual(["codex"]);
		expect(await client.edit(snapshot, "medium", change, settled)).toBeUndefined();
		expect(invoke).toHaveBeenCalledOnce();
		expect(await client.edit(snapshot, "medium", change, changed)).toBeDefined();
		expect(invoke).toHaveBeenLastCalledWith("dure_backend_request", expect.objectContaining({
			body: { schemaVersion: 1, expectedRevision: 4, level: "medium", change },
		}));
		expect(invoke).toHaveBeenCalledTimes(2);
	});

	it("does not save a list on consent alone or reuse consent after cancel", async () => {
		const invoke = vi.fn().mockResolvedValue(response(server));
		const client = createWorkLevelsClient(invoke);
		const snapshot = (await client.read(profile(server), server))!;
		const failed = { login: confirmed, result: { state: "failed" as const } };
		const first = client.suggestions(snapshot, [failed], ["claude"]);
		expect(first?.failed).toEqual(["claude"]);
		expect(first?.unconfirmed).toEqual([]);
		client.close();
		const next = (await client.read(profile(server), server))!;
		expect(next.levels.medium).toBeUndefined();
		client.suggestions(next, [failed], ["claude"]);
		expect(await client.edit(next, "medium", { kind: "set", choices: [] }, first)).toBeUndefined();
		expect(invoke).toHaveBeenCalledTimes(2);
	});

	it("keeps saved rows editable while a catalog is pending", async () => {
		const invoke = vi.fn().mockResolvedValueOnce(response(server)).mockResolvedValueOnce(response(server, 5));
		const client = createWorkLevelsClient(invoke);
		const snapshot = (await client.read(profile(server), server))!;
		client.suggestions(snapshot, [{ login: confirmed, result: { state: "pending" } }], ["claude"]);
		expect(await client.edit(snapshot, "hard", { kind: "set", choices: [] })).toBeDefined();
	});
});
