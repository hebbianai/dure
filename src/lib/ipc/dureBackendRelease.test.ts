import { describe, expect, it, vi } from "vitest";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { observeDureBackendRelease } from "@/lib/ipc/dureBackendRelease";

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

	it("reads a profile without the release capability as a backend from before the report", async () => {
		const invoke = vi.fn(async () => {
			throw {
				code: "backend_transport_capability_missing",
				message: "the selected backend does not declare a required capability",
				details: { capability: "backend.release.v1" },
			};
		});

		await expect(observeDureBackendRelease(authority, invoke)).resolves.toEqual(
			{ state: "unreported" },
		);
	});

	it("does not guess when the backend could not be asked or answered oddly", async () => {
		const unreachable = vi.fn(async () => {
			throw { code: "backend_transport_unavailable", message: "ssh failed" };
		});
		const otherCapability = vi.fn(async () => {
			throw {
				code: "backend_transport_capability_missing",
				message: "missing",
				details: { capability: "backend.persistent_connection.v1" },
			};
		});

		for (const invoke of [
			unreachable,
			otherCapability,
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
