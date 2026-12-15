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
	/** The registered SSH Host the profile was pinned for, as the CLI recorded
	 * it (`backend-hosts.json`); absent for one pinned before that, or by
	 * hand. */
	hostId?: string;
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

/** A Host ID as the app makes them (src-tauri `ssh::accepted::valid_host_id`). */
const SSH_HOST_ID = /^[A-Za-z0-9_-]{1,2048}$/;

/** A profile's `target` and the Host it was pinned for, as another window
 * published them; undefined unless both read whole. */
export function parseProfileHostEvidence(
	value: unknown,
): ProfileHostEvidence | undefined {
	const entry = asRecord(value);
	if (!entry) return undefined;
	try {
		return {
			target: parseBackendPresentationTarget(asRecord(entry.target) ?? {}, () => {
				throw new Error("invalid");
			}),
			...linkedHostId(entry.hostId, () => {
				throw new Error("invalid");
			}),
		};
	} catch {
		return undefined;
	}
}

function linkedHostId(
	value: unknown,
	fail: () => never = invalidProfileList,
): { hostId?: string } {
	if (value === undefined) return {};
	return typeof value === "string" && SSH_HOST_ID.test(value)
		? { hostId: value }
		: fail();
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
			...linkedHostId(entry.hostId),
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

/** What tells which registered SSH Host a profile is the backend of. */
export type ProfileHostEvidence = Pick<
	DureBackendProfileSummary,
	"target" | "hostId"
>;

/** The registered Host `target` names, when its coordinates agree with the
 * Host's, by the rule every SSH route is checked with. */
function presentedHost(
	target: BackendPresentationTarget,
	hosts: readonly SshHostConfig[],
): SshHostConfig | undefined {
	if (target.source !== "ssh") return undefined;
	try {
		return resolveBackendPresentationSshHost(target, hosts, (code) => {
			throw new Error(code);
		});
	} catch {
		return undefined;
	}
}

/** The registered SSH Host whose backend `profile` is: the Host it was
 * pinned for while its address is still the profile's; for one pinned before
 * the CLI recorded Hosts, the one Host its address reaches, unless another
 * profile was pinned for that Host. `profiles` is the whole catalog. */
export function sshHostOfProfile<Profile extends ProfileHostEvidence>(
	profile: Profile,
	profiles: readonly Profile[],
	hosts: readonly SshHostConfig[],
): SshHostConfig | undefined {
	if (profile.hostId !== undefined) return pinnedForHost(profile, hosts);
	const host = presentedHost(profile.target, hosts);
	return host &&
		!profiles.some((other) => pinnedForHost(other, [host]) !== undefined)
		? host
		: undefined;
}

/** The Host `profile` was pinned for, while their addresses agree. */
function pinnedForHost(
	{ target, hostId }: ProfileHostEvidence,
	hosts: readonly SshHostConfig[],
): SshHostConfig | undefined {
	const host = hosts.find((candidate) => candidate.id === hostId);
	return host && target.source === "ssh"
		? presentedHost({ ...target, hostId: host.id }, [host])
		: undefined;
}

/** The route of the one backend profile that serves a registered SSH Host
 * (`sshHostOfProfile`). Undefined when none does, or more than one profile
 * pinned before Hosts were recorded reaches it. Rejects when one does and
 * can't be used, so that a Host whose backend needs attention never reads as
 * a Host without a backend. */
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
	const profiles = await profilesIfAny(runtime.profiles);
	const serving = profiles.filter(
		(profile) => sshHostOfProfile(profile, profiles, hosts)?.id === hostId,
	);
	return serving.length === 1 ? runtime.resolve(serving[0].id) : undefined;
}
