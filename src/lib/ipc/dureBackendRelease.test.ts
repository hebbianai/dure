import { describe, expect, it, vi } from "vitest";
import { observeDureBackendRelease } from "@/lib/ipc/dureBackendRelease";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";

const authority: DureBackendRouteAuthorityV1 = {
	schemaVersion: 1,
	profileId: "build-host",
	revision: `sha256:${"a".repeat(64)}`,
	backend: { id: "backend-build", generation: "generation-7" },
	target: {
		source: "ssh",
		hostId: "build-host",
		remote: { host: "build.example.test", port: 22, user: "dure" },
	},
};

function answering(result: Record<string, unknown>) {
	return vi.fn(async () => ({
		schemaVersion: 1,
		backendId: "backend-build",
		backendGeneration: "generation-7",
		routeAuthority: authority,
		result,
	}));
}

describe("observeDureBackendRelease", () => {
	it("checks a late release request with the same profile's ping before marking rows unreachable", async () => {
		const invoke = answering({ schemaVersion: 1 }).mockRejectedValueOnce({ code: "backend_transport_timeout" });
		await expect(observeDureBackendRelease(authority, invoke)).resolves.toEqual({ state: "unknown" });
		expect(invoke).toHaveBeenLastCalledWith("dure_backend_request", expect.objectContaining({
			operation: "backend.ping", route: { kind: "exact", authority },
		}));
	});

	it("asks the backend on the exact route it was given", async () => {
		const invoke = answering({ schemaVersion: 1, version: "0.2.63" });

		await expect(observeDureBackendRelease(authority, invoke)).resolves.toEqual(
			{ state: "reported", version: "0.2.63" },
		);
		expect(invoke).toHaveBeenCalledWith("dure_backend_request", {
			route: { kind: "exact", authority },
			operation: "backend.release",
			body: { schemaVersion: 1 },
		});
	});

	it("asks whether it waits for an older backend, which one from before the question refuses", async () => {
		const asked = (second: () => unknown) =>
			vi.fn(async (_command: string, arguments_: Record<string, unknown>) =>
				(arguments_.body as { waitsForPrevious?: boolean }).waitsForPrevious
					? second()
					: answering({ schemaVersion: 1, version: "0.2.150" })(),
			);
		const waits = (waitsForPrevious: unknown) =>
			asked(() =>
				answering({
					schemaVersion: 1,
					version: "0.2.150",
					waitsForPrevious,
				})(),
			);
		const reported = { state: "reported", version: "0.2.150" };
		const before = Date.now();

		const waiting = await observeDureBackendRelease(
			authority,
			waits({
				sinceMs: 1,
				waitedMs: 180_000,
				long: true,
				release: "0.2.146",
			}),
		);
		expect(waiting).toMatchObject({
			...reported,
			waitsForPrevious: { long: true, release: "0.2.146" },
		});
		// By this computer's clock: the server's may be another.
		const sinceMs =
			waiting.state === "reported" ? waiting.waitsForPrevious?.sinceMs : 0;
		expect(sinceMs).toBeGreaterThanOrEqual(before - 180_000);
		expect(sinceMs).toBeLessThanOrEqual(Date.now() - 180_000);

		for (const invoke of [
			waits(null),
			waits({ waitedMs: "long" }),
			asked(() => {
				throw { code: "backend_release_invalid", message: "refused" };
			}),
		]) {
			await expect(
				observeDureBackendRelease(authority, invoke),
			).resolves.toEqual(reported);
		}
	});

	it("parses failingLoops from backend.release troubles and drops malformed or unsafe places", async () => {
		const invoke = vi.fn(
			async (_command: string, arguments_: Record<string, unknown>) =>
				(arguments_.body as { waitsForPrevious?: boolean }).waitsForPrevious
					? answering({
							schemaVersion: 1,
							version: "0.3.171",
							waitsForPrevious: null,
							failingLoops: [
								{
									loop: "pull_requests",
									place: "control-plane/src/pull_requests.rs:42",
									sinceMs: 1_700_000_000_000,
								},
								{
									loop: "pull_requests",
									place: "control-plane/src/pull_requests.rs:99",
									sinceMs: 1_700_000_000_001,
								},
								{
									loop: "schedules",
									place: "/Users/alice/private/file.rs:10",
									sinceMs: -1,
								},
								{
									loop: "first_prompt",
									place: "../escape.rs:5",
									sinceMs: 1_700_000_000_002,
								},
								{
									loop: "idle",
									place: "./local.rs:5",
									sinceMs: 9_000_000_000_000_000,
								},
								{
									loop: "Not Valid",
									place: "a.rs:1",
									sinceMs: 10,
								},
							],
						})()
					: answering({ schemaVersion: 1, version: "0.3.171" })(),
		);

		await expect(observeDureBackendRelease(authority, invoke)).resolves.toEqual(
			{
				state: "reported",
				version: "0.3.171",
				failingLoops: [
					{
						loop: "pull_requests",
						place: "control-plane/src/pull_requests.rs:42",
						sinceMs: 1_700_000_000_000,
					},
					{
						loop: "schedules",
						place: null,
						sinceMs: null,
					},
					{
						loop: "first_prompt",
						place: null,
						sinceMs: 1_700_000_000_002,
					},
					{
						loop: "idle",
						place: null,
						sinceMs: null,
					},
				],
			},
		);
	});

	it("pings a profile without the release capability to learn whether its backend answers", async () => {
		const missing = {
			code: "backend_transport_capability_missing",
			message: "the selected backend does not declare a required capability",
			details: { capability: "backend.release.v1" },
		};
		const answers = answering({ schemaVersion: 1, status: "ready" });
		const invoke = vi.fn(
			async (_command: string, arguments_: Record<string, unknown>) => {
				if (arguments_.operation === "backend.release") throw missing;
				return answers();
			},
		);

		await expect(observeDureBackendRelease(authority, invoke)).resolves.toEqual(
			{ state: "unreported" },
		);
		expect(invoke).toHaveBeenLastCalledWith("dure_backend_request", {
			route: { kind: "exact", authority },
			operation: "backend.ping",
			body: { schemaVersion: 1 },
		});

		const silent = vi.fn(
			async (_command: string, arguments_: Record<string, unknown>) => {
				throw arguments_.operation === "backend.release"
					? missing
					: { code: "backend_transport_ssh_failed", message: "ssh exited" };
			},
		);
		await expect(observeDureBackendRelease(authority, silent)).resolves.toEqual(
			{ state: "unreachable" },
		);
	});

	it("reads a transport that got no answer as unreachable", async () => {
		for (const code of [
			"backend_transport_unavailable",
			"backend_transport_ssh_failed",
			"backend_transport_ssh_route_unresolved",
			"backend_transport_ssh_route_refused",
			"backend_transport_ssh_route_failed",
			"backend_transport_ssh_route_unsupported",
			"backend_transport_jump_host_untrusted",
			"backend_transport_timeout",
			"backend_transport_reference_unavailable",
		]) {
			const invoke = vi.fn(async () => {
				throw { code, message: "no answer" };
			});
			await expect(
				observeDureBackendRelease(authority, invoke),
			).resolves.toEqual({ state: "unreachable" });
		}
	});

	it("names the jump host that stopped the way to it", async () => {
		const jumpHost = { name: "bastion-2", failure: "refused" };
		const invoke = vi.fn(async () => {
			throw {
				code: "backend_transport_ssh_route_failed",
				message: "the connection to the jump host bastion-2 was refused",
				details: { routeCode: "hmux_ssh_jump_host_failed", jumpHost },
			};
		});
		await expect(observeDureBackendRelease(authority, invoke)).resolves.toEqual(
			{ state: "unreachable", jumpHost },
		);
	});

	it("keeps that the login shell found no gateway, only from the code and detail that say so", async () => {
		const observe = (error: unknown) =>
			observeDureBackendRelease(
				authority,
				vi.fn(async () => {
					throw error;
				}),
			);
		const failed = { code: "backend_transport_ssh_failed", message: "ended" };
		await expect(
			observe({ ...failed, details: { gateway: "notFound" } }),
		).resolves.toEqual({ state: "unreachable", gatewayNotFound: true });
		for (const error of [
			{ ...failed, details: { gateway: "lost" } },
			{
				code: "backend_transport_timeout",
				message: "no answer",
				details: { gateway: "notFound" },
			},
		])
			await expect(observe(error)).resolves.toEqual({ state: "unreachable" });
	});

	it("reads a backend another generation replaced as replaced", async () => {
		const invoke = vi.fn(async () => {
			throw {
				code: "backend_transport_generation_mismatch",
				message: "the backend this profile pins was replaced on its host",
			};
		});
		await expect(observeDureBackendRelease(authority, invoke)).resolves.toEqual(
			{ state: "replaced" },
		);
	});

	it("reads a profile that pins no host key as not pinned, never as unreachable", async () => {
		const invoke = vi.fn(async () => {
			throw {
				code: "backend_transport_host_key_not_pinned",
				message: "backend profile pins no host key",
			};
		});
		await expect(observeDureBackendRelease(authority, invoke)).resolves.toEqual(
			{ state: "notPinned" },
		);
	});

	it("does not call a backend unreachable when it answered oddly or this computer refused", async () => {
		const otherCapability = vi.fn(async () => {
			throw {
				code: "backend_transport_capability_missing",
				message: "missing",
				details: { capability: "backend.persistent_connection.v1" },
			};
		});
		const refusals = [
			"recovering",
			"backend_transport_handshake_mismatch",
			"backend_transport_malformed_response",
			"backend_transport_queue_timeout",
			"backend_transport_profile_changed",
		].map((code) =>
			vi.fn(async () => {
				throw { code, message: "refused" };
			}),
		);
		// A route that could not be read, with no code of its own.
		const noCode = vi.fn(async () => {
			throw new Error("route");
		});

		for (const invoke of [
			otherCapability,
			...refusals,
			noCode,
			answering({ schemaVersion: 1, version: "0.2" }),
			answering({ schemaVersion: 1, version: "0.2.63", extra: true }),
			answering({ schemaVersion: 1 }),
		]) {
			await expect(
				observeDureBackendRelease(authority, invoke),
			).resolves.toEqual({ state: "unknown" });
		}
	});
});
