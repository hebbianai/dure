import { invoke } from "@tauri-apps/api/core";
import {
	type BackendPresentationTarget,
	parseBackendPresentationTarget,
	resolveBackendPresentationSshHost,
} from "@/lib/cli/backendPresentationTarget";
import {
	HOST_BACKEND_MOVED_CODE,
	HOST_BACKEND_SHARED_CODE,
	resolveSelectedDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackend";
import { isBackendReleaseVersion } from "@/lib/ipc/dureBackendRelease";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import {
	isDureBackendProfileIdV1,
	isDureSshHostIdV1,
} from "@/lib/ipc/dureProtocolIdentity";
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
	/** The update another computer made to its backend that this computer's
	 * CLI followed by itself (`dure backend repin --if-updated`, #1995): the
	 * release it runs since, and when it was pinned. Absent once a person
	 * pinned it, and for every pin before that. */
	lastAutomaticRepin?: { readonly toRelease: string; readonly atMs: number };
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

function linkedHostId(value: unknown): { hostId?: string } {
	if (value === undefined) return {};
	return isDureSshHostIdV1(value) ? { hostId: value } : invalidProfileList();
}

function followedUpdate(
	value: unknown,
): Pick<DureBackendProfileSummary, "lastAutomaticRepin"> {
	if (value === undefined) return {};
	const note = asRecord(value);
	return note &&
		isBackendReleaseVersion(note.toRelease) &&
		Number.isSafeInteger(note.atMs) &&
		Number(note.atMs) > 0
		? {
				lastAutomaticRepin: {
					toRelease: note.toRelease,
					atMs: Number(note.atMs),
				},
			}
		: invalidProfileList();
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
			...followedUpdate(entry.lastAutomaticRepin),
			missingCapabilities,
			protocolSupported: entry.protocolSupported,
		};
	});
}

/** A computer whose backend was never set up has no catalog: it has no
 * profiles. A catalog that is there and can't be read stays an error. */
export async function listDureBackendProfilesIfAny(
	list: typeof listDureBackendProfiles = listDureBackendProfiles,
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
type ProfileHostEvidence = Pick<
	DureBackendProfileSummary,
	"id" | "target" | "hostId"
>;

/** What runs on a registered SSH Host, as the catalog says: no backend; the
 * profile that is its backend; several profiles pinned before Hosts were
 * recorded, none of them chosen; the profile pinned for it, which still
 * dials the address the Host had then; or a backend at an address another
 * registered Host has too (`twinHostId`), whose runs this app can't place
 * on one Host. `pinned` says whether that one was pinned for this Host. */
export type HostBackend =
	| { readonly kind: "none" }
	| { readonly kind: "one" | "moved"; readonly profileId: string }
	| {
			readonly kind: "shared";
			readonly profileId: string;
			readonly pinned: boolean;
			readonly twinHostId: string;
	  }
	| { readonly kind: "ambiguous"; readonly profileIds: readonly string[] };

/** What runs on SSH Host `hostId`, by `profiles`, the whole catalog. The
 * one answer New agent, Settings → Backends and removing a Host act on. */
export function hostBackend(
	hostId: string,
	profiles: readonly ProfileHostEvidence[],
	hosts: readonly SshHostConfig[],
): HostBackend {
	const pinned = profiles.find((profile) => profile.hostId === hostId);
	if (pinned && !pinnedForHost(pinned, hosts))
		return { kind: "moved", profileId: pinned.id };
	const shared = sharedAddress(hostId, pinned, profiles, hosts);
	if (shared) return shared;
	if (pinned) return { kind: "one", profileId: pinned.id };
	const reaching = profiles.filter(
		(profile) => sshHostOfProfile(profile, profiles, hosts)?.id === hostId,
	);
	if (reaching.length === 0) return { kind: "none" };
	return reaching.length === 1
		? { kind: "one", profileId: reaching[0].id }
		: { kind: "ambiguous", profileIds: reaching.map((profile) => profile.id) };
}


/** The backend at SSH Host `hostId`'s address when another registered Host
 * has that address too. A run is placed on a Host by the address its
 * backend dials (`resolveBackendPresentationSshHost`), which then names two
 * Hosts: an agent started there would run where this app can't show it. The
 * profile pinned for the Host, else one pinned for none, else one pinned for
 * the other Host, that dials it. */
function sharedAddress(
	hostId: string,
	pinned: ProfileHostEvidence | undefined,
	profiles: readonly ProfileHostEvidence[],
	hosts: readonly SshHostConfig[],
): HostBackend | undefined {
	const host = hosts.find((candidate) => candidate.id === hostId);
	if (!host) return undefined;
	const dials = (profile: ProfileHostEvidence, candidate: SshHostConfig) =>
		pinnedForHost({ ...profile, hostId: candidate.id }, [candidate]) !==
		undefined;
	const dialling = profiles.filter((candidate) => dials(candidate, host));
	const profile =
		pinned ??
		dialling.find((candidate) => candidate.hostId === undefined) ??
		dialling[0];
	if (!profile || placementFailure(profile.target, hosts) !== AMBIGUOUS)
		return undefined;
	const twin = hosts.find(
		(candidate) => candidate.id !== hostId && dials(profile, candidate),
	);
	return twin
		? {
				kind: "shared",
				profileId: profile.id,
				pinned: profile === pinned,
				twinHostId: twin.id,
			}
		: undefined;
}

const AMBIGUOUS = "client_backend_host_ambiguous";

/** Why runs on `target`'s backend can't be placed on one registered Host,
 * by the rule run placement uses; undefined when they can. */
function placementFailure(
	target: BackendPresentationTarget,
	hosts: readonly SshHostConfig[],
): string | undefined {
	if (target.source !== "ssh") return undefined;
	try {
		resolveBackendPresentationSshHost(target, hosts, (code) => {
			throw Object.assign(new Error(code), { code });
		});
		return undefined;
	} catch (error) {
		return asRecord(error)?.code as string | undefined;
	}
}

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
export function sshHostOfProfile(
	profile: ProfileHostEvidence,
	profiles: readonly ProfileHostEvidence[],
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
 * (`hostBackend`). Undefined when none does, or several profiles pinned
 * before Hosts were recorded reach it and none was chosen. Rejects when the
 * Host's profile can't be used, also when it was pinned for the Host's
 * earlier address, so that a Host whose backend needs attention never reads
 * as a Host without a backend. */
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
	const backend = hostBackend(
		hostId,
		await listDureBackendProfilesIfAny(runtime.profiles),
		hosts,
	);
	switch (backend.kind) {
		case "one":
			return runtime.resolve(backend.profileId);
		case "moved":
			throw Object.assign(
				new Error("the Host's backend profile dials the Host's earlier address"),
				{ code: HOST_BACKEND_MOVED_CODE },
			);
		case "shared":
			throw Object.assign(
				new Error("another registered Host has the address of this Host's backend"),
				{ code: HOST_BACKEND_SHARED_CODE },
			);
		default:
			return undefined;
	}
}
