import { invoke } from "@tauri-apps/api/core";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import {
	type DureBackendRouteAuthorityV1,
	resolveDureBackendSshHost,
} from "@/lib/ipc/dureBackendRoute";
import { isDureBackendProfileIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import type { SshHostConfig } from "@/types";

/** A backend profile as a picker names it. */
export interface DureBackendProfileChoice {
	id: string;
	default: boolean;
	kind: "local" | "ssh";
}

export interface DureBackendProfileSummary extends DureBackendProfileChoice {
	/** What this app can ask a backend for that the profile's backend did not
	 * declare when the profile was added (#1751). */
	missingCapabilities: readonly string[];
	/** Whether the profile's backend speaks this app's protocol. */
	protocolSupported: boolean;
}

const MAX_MISSING_CAPABILITIES = 1024;

function capabilityList(value: unknown): readonly string[] | undefined {
	return Array.isArray(value) &&
		value.length <= MAX_MISSING_CAPABILITIES &&
		value.every(
			(capability) =>
				typeof capability === "string" &&
				capability.length > 0 &&
				capability.length <= 128,
		)
		? value
		: undefined;
}

/** The catalog, read once more when the CLI replaced it during the read. */
async function readProfileCatalog(): Promise<unknown> {
	try {
		return await invoke("dure_backend_profiles");
	} catch (error) {
		if (asRecord(error)?.code !== "backend_transport_profile_changed")
			throw error;
		return invoke("dure_backend_profiles");
	}
}

export async function listDureBackendProfiles(): Promise<
	DureBackendProfileSummary[]
> {
	const result = asRecord(await readProfileCatalog());
	if (result?.schemaVersion !== 1 || !Array.isArray(result.profiles))
		throw new Error("backend_profiles_response_invalid");
	return result.profiles.map((value: unknown) => {
		const entry = asRecord(value);
		const missingCapabilities = capabilityList(entry?.missingCapabilities);
		if (
			!entry ||
			!isDureBackendProfileIdV1(entry.id) ||
			typeof entry.default !== "boolean" ||
			!["local", "ssh"].includes(String(entry.kind)) ||
			!missingCapabilities ||
			typeof entry.protocolSupported !== "boolean"
		)
			throw new Error("backend_profiles_response_invalid");
		return {
			id: entry.id,
			default: entry.default,
			kind: entry.kind as "local" | "ssh",
			missingCapabilities,
			protocolSupported: entry.protocolSupported,
		};
	});
}

/** The route of the one backend profile that serves a registered SSH Host,
 * matched by the same transport coordinates every SSH route is checked with.
 * Undefined when no profile reaches the Host, or more than one does. */
export async function resolveSshHostDureBackendRouteAuthority(
	hostId: string,
	hosts: readonly SshHostConfig[],
	runtime: {
		readonly profiles: typeof listDureBackendProfiles;
		readonly resolve: typeof resolveSelectedDureBackendRouteAuthority;
	} = {
		profiles: listDureBackendProfiles,
		resolve: resolveSelectedDureBackendRouteAuthority,
	},
): Promise<DureBackendRouteAuthorityV1 | undefined> {
	const profiles = (await runtime.profiles()).filter(
		(profile) => profile.kind === "ssh",
	);
	const routes = await Promise.all(
		profiles.map((profile) =>
			runtime.resolve(profile.id).catch(() => undefined),
		),
	);
	const serving = routes.filter((route) => {
		if (!route) return false;
		try {
			return (
				resolveDureBackendSshHost(route, hosts, (code) => {
					throw new Error(code);
				}).id === hostId
			);
		} catch {
			return false;
		}
	});
	return serving.length === 1 ? serving[0] : undefined;
}
