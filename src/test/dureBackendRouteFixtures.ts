import type { BackendPresentationTarget } from "@/lib/cli/backendPresentationTarget";
import type {
	DureBackendProfileSummary,
	ProfileHostEvidence,
} from "@/lib/ipc/dureBackendProfiles";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";

export function testDureBackendRouteAuthority(
	backendId: string,
	generation: string,
	profileId = "local",
): DureBackendRouteAuthorityV1 {
	return {
		schemaVersion: 1,
		profileId,
		revision: `sha256:${"a".repeat(64)}`,
		backend: { id: backendId, generation },
		target: testTarget(profileId),
	};
}

function testTarget(profileId: string): BackendPresentationTarget {
	return profileId === "local"
		? { source: "local", hostId: "local" }
		: {
				source: "ssh",
				hostId: profileId,
				remote: { host: "backend.example.test", port: 22, user: "dure" },
			};
}

/** Where a profile in a backend status points, linked to no Host. */
export function testProfileEvidence(profileId: string): ProfileHostEvidence {
	return { target: testTarget(profileId) };
}

/** A profile list entry whose backend lacks nothing this app asks for. */
export function testDureBackendProfile(
	id: string,
	kind: DureBackendProfileSummary["kind"],
	overrides: Partial<DureBackendProfileSummary> = {},
): DureBackendProfileSummary {
	return {
		id,
		default: false,
		kind,
		target: testTarget(id),
		missingCapabilities: [],
		protocolSupported: true,
		...overrides,
	};
}
