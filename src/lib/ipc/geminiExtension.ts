import { createDureBackendRequester } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { asRecord } from "@/lib/payloadGuards";

export interface GeminiHome {
	readonly key: string;
	readonly home: string;
	readonly directory: string | null;
	readonly dismissed: boolean;
}

export interface GeminiExtensions {
	readonly authority: DureBackendRouteAuthorityV1;
	readonly source: string;
	readonly homes: readonly GeminiHome[];
}

// A remote setup command is submitted as one terminal line. Never admit
// terminal controls, fish backslash escapes or csh history expansion.
function absolutePath(value: unknown): value is string {
	return typeof value === "string" && value.startsWith("/") && !/[\p{Cc}\\!]/u.test(value);
}

function validHome(value: unknown): value is GeminiHome {
	const row = asRecord(value);
	return !!row && absolutePath(row.home) && typeof row.dismissed === "boolean" &&
		typeof row.key === "string" && /^[a-f0-9]{64}$/.test(row.key) &&
		(row.directory === null || (typeof row.directory === "string" &&
			/^gemini-[\p{L}\p{N}_-]+$/u.test(row.directory) && row.home.endsWith(`/accounts/${row.directory}`)));
}

export async function geminiExtensions(
	profileId: string,
	authority?: DureBackendRouteAuthorityV1,
	dismiss?: string,
): Promise<GeminiExtensions | undefined> {
	const request = createDureBackendRequester({
		profileId,
		invalidResponseCode: "provider_extension_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "provider_extension_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "provider_extension_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	const { result, routeAuthority } = await request(
		"provider_extension.gemini",
		{ schemaVersion: 1, ...(dismiss && { dismiss }) },
		authority ? { kind: "exact", authority } : { kind: "complete_selected_snapshot" },
	);
	const { source, homes } = result;
	if (routeAuthority.profileId !== profileId || result.schemaVersion !== 1 || !absolutePath(source) ||
		!source.endsWith("/gemini-extensions/dure-lifecycle-v2") ||
		!Array.isArray(homes) || !homes.every(validHome)) return;
	return { authority: routeAuthority, source, homes };
}
