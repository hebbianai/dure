import { afterEach, describe, expect, it, vi } from "vitest";
import {
	copyAccountServers,
	listAccountServers,
} from "@/lib/ipc/dureAccountServers";

const request = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureBackend", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureBackend")>()),
	createDureBackendRequester: () => request,
}));
afterEach(() => request.mockReset());

const between = { provider: "codex", from: "work", to: "personal" };
const server = {
	name: "linear",
	runs: { kind: "command", text: "npx", argumentCount: 3 },
	secretPlaces: [{ place: "env", names: ["KEY"] }],
	revision: "r1",
} as const;

describe("the servers of an account's own", () => {
	it("are asked for with the account they may go to, or without", async () => {
		request.mockResolvedValue({ result: { schemaVersion: 1, servers: [server] } });
		expect(await listAccountServers(between)).toEqual([server]);
		await listAccountServers({ provider: "codex", from: "work" });
		expect(request.mock.calls).toEqual([
			[
				"provider_credential_profile.servers.list",
				{
					schemaVersion: 1,
					providerId: "codex",
					fromCredentialId: "work",
					toCredentialId: "personal",
				},
			],
			[
				"provider_credential_profile.servers.list",
				{ schemaVersion: 1, providerId: "codex", fromCredentialId: "work" },
			],
		]);
	});

	it("are copied as they were shown", async () => {
		const copied = [{ name: "linear", outcome: "already_there" }];
		request.mockResolvedValue({ result: { schemaVersion: 1, servers: copied } });
		expect(await copyAccountServers(between, [server])).toEqual(copied);
		expect(request).toHaveBeenCalledWith(
			"provider_credential_profile.servers.copy",
			expect.objectContaining({ servers: [{ name: "linear", revision: "r1" }] }),
		);
	});

	it("are not guessed from an answer the app can't read", async () => {
		for (const servers of [
			undefined,
			[{ ...server, runs: { kind: "later", text: "a" } }],
			[{ ...server, runs: { kind: "command", text: "npx" } }],
			[{ ...server, secretPlaces: [{ place: "env" }] }],
			[{ ...server, revision: undefined }],
		]) {
			request.mockResolvedValue({ result: { schemaVersion: 1, servers } });
			await expect(listAccountServers(between)).rejects.toMatchObject({
				code: "account_servers_response_invalid",
			});
		}
		request.mockResolvedValue({
			result: { schemaVersion: 1, servers: [{ name: "a", outcome: "later" }] },
		});
		await expect(copyAccountServers(between, [server])).rejects.toThrow();
	});
});
