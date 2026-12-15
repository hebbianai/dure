import { invoke } from "@tauri-apps/api/core";
import {
	type BackendPresentationTarget,
	parseBackendPresentationTarget,
	resolveBackendPresentationSshHost,
} from "@/lib/cli/backendPresentationTarget";
import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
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
	/** The computer the profile's backend runs on. */
	target: BackendPresentationTarget;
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

function invalidProfileList(): never {
	throw new Error("backend_profiles_response_invalid");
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
		return invalidProfileList();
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
			return invalidProfileList();
		const target = parseBackendPresentationTarget(
			asRecord(entry.target) ?? {},
			invalidProfileList,
		);
		if (target.source !== entry.kind) return invalidProfileList();
		return {
			id: entry.id,
			default: entry.default,
			kind: target.source,
			target,
			missingCapabilities,
			protocolSupported: entry.protocolSupported,
		};
	});
}

/** A computer whose backend was never set up has no catalog: it has no
 * profiles. A catalog that is there and can't be read stays an error. */
async function profilesIfAny(
	list: typeof listDureBackendProfiles,
): Promise<DureBackendProfileSummary[]> {
	try {
		return await list();
	} catch (error) {
		if (asRecord(error)?.code === "backend_transport_profile_unavailable")
			return [];
		throw error;
	}
}

function servesSshHost(
	{ target }: DureBackendProfileSummary,
	hostId: string,
	hosts: readonly SshHostConfig[],
): boolean {
	if (target.source !== "ssh") return false;
	try {
		return (
			resolveBackendPresentationSshHost(target, hosts, (code) => {
				throw new Error(code);
			}).id === hostId
		);
	} catch {
		return false;
	}
}

/** The route of the one backend profile that serves a registered SSH Host,
 * matched by the same transport coordinates every SSH route is checked with.
 * Undefined when no profile reaches the Host, or more than one does. Rejects
 * when one does and can't be used, so that a Host whose backend needs
 * attention never reads as a Host without a backend. */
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
	const serving = (await profilesIfAny(runtime.profiles)).filter((profile) =>
		servesSshHost(profile, hostId, hosts),
	);
	return serving.length === 1 ? runtime.resolve(serving[0].id) : undefined;
}
