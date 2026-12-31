import { workLevelStorageAvailable } from "./dureWorkLevels";
import { invoke } from "@tauri-apps/api/core";
import {
	type BackendPresentationTarget,
	parseBackendPresentationTarget,
	reachesSshHost,
	resolveBackendPresentationSshHost,
} from "@/lib/cli/backendPresentationTarget";
import { t } from "@/lib/i18n";
import {
	DureBackendRequestError,
	HOST_BACKEND_MOVED_CODE,
	HOST_BACKEND_SHARED_CODE,
	resolveSelectedDureBackendRouteAuthority,
} from "@/lib/ipc/dureBackend";
import { isBackendReleaseVersion } from "@/lib/ipc/dureBackendRelease";
import {
	type DureBackendRouteAuthorityV1,
	resolveExactDureBackendSshHost,
} from "@/lib/ipc/dureBackendRoute";
import { isDureBackendProfileIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import { sameSshAddress } from "@/lib/ssh/sshAddress";
import type { SshHostConfig } from "@/types";

/** A backend profile as a picker names it. */
export interface DureBackendProfileChoice {
	id: string;
	default: boolean;
	kind: "local" | "ssh";
}

export interface DureBackendProfileSummary extends DureBackendProfileChoice {
	/** The computer the profile's backend runs on, with the registered SSH
	 * Host the profile was pinned for, as the CLI recorded it
	 * (`backend-hosts.json`): absent for one pinned before that, or by hand. */
	target: BackendPresentationTarget;
	/** The file with the profile's link was there and could not be read: which
	 * Host it was pinned for is not known, nor that it was pinned for none
	 * (#4302). Whatever deletes by the link must not go on. */
	hostLinkUnread?: true;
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
	/** A server whose backend takes this app's answers about folders (#3460). */
	takesFolderAnswers?: true;
	/** The host declared both the read-only suggestion and the Auto start. */
	offersProviderChoice?: true;
	offersResumeChoice?: true;
	remembersResumeChoice?: true;
	storesWorkLevels?: true;
	offersWorkLevelChoice?: true;
	/** Queued starts by kind require two additional optional capabilities. */
	offersQueuedWorkLevelChoice?: true;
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
		const offersWorkLevelChoice =
			entry.protocolSupported && entry.offersProviderChoice === true &&
			entry.offersWorkLevelChoice === true;
		return {
			id: entry.id,
			default: entry.default,
			kind: target.source,
			target,
			...(entry.hostLinkUnread === true && { hostLinkUnread: true as const }),
			...followedUpdate(entry.lastAutomaticRepin),
			missingCapabilities,
			protocolSupported: entry.protocolSupported,
			...(entry.takesFolderAnswers === true && { takesFolderAnswers: true as const }),
			...(workLevelStorageAvailable(entry) && { storesWorkLevels: true as const }),
			...(offersWorkLevelChoice && { offersWorkLevelChoice: true as const }),
			...(offersWorkLevelChoice && entry.offersQueuedWorkLevelChoice === true &&
				{ offersQueuedWorkLevelChoice: true as const }),
			...(entry.offersProviderChoice === true && { offersProviderChoice: true as const }),
			...(entry.protocolSupported && entry.offersResumeChoice === true && {
				offersResumeChoice: true as const,
				...(target.source === "local" && entry.id === "local" &&
					entry.remembersResumeChoice === true && { remembersResumeChoice: true as const }),
			}),
		};
	});
}

/** Whether `profileId`'s backend speaks this app's protocol and declared
 * `capability` when the profile was added. */
export function backendProfileDeclares(
	profileId: string,
	profiles: readonly DureBackendProfileSummary[],
	capability: string,
): boolean {
	const profile = profiles.find((one) => one.id === profileId);
	return (
		profile?.protocolSupported === true &&
		!profile.missingCapabilities.includes(capability)
	);
}

/** A computer whose backend was never set up has no catalog: it has no
 * profiles. A catalog that is there and can't be read stays an error, with a
 * code of its own (`backend_transport_profile_unreadable`). */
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
export type ProfileHostEvidence = Pick<
	DureBackendProfileSummary,
	"id" | "target" | "hostLinkUnread"
>;

/** Group by the address the profile dials, even if its Host was edited. */
export function backendProfileIds(
	profileId: string,
	profiles: readonly ProfileHostEvidence[],
): ReadonlySet<string> {
	const own = profiles.find(({ id }) => id === profileId)?.target;
	return new Set([
		profileId,
		...profiles
			.filter(
				({ target }) =>
					own?.source === "ssh" &&
					target.source === "ssh" &&
					sameSshAddress(own.remote, target.remote),
			)
			.map(({ id }) => id),
	]);
}

/** The registered SSH Host `profile` was pinned for, as the CLI recorded it;
 * undefined for one it recorded none for. */
export function linkedHostId({
	target,
}: Pick<ProfileHostEvidence, "target">): string | undefined {
	return target.source === "ssh" ? target.appHostId : undefined;
}

/** What runs on a registered SSH Host, as the catalog says: no backend; the
 * profile that is its backend; several profiles pinned before Hosts were
 * recorded, none of them chosen; the profile pinned for it, which still
 * dials the address the Host had then; or a backend at its address that is
 * another Host's there (`twinHostId`), or could be either's, so no profile is
 * this Host's until it is set up here too. */
export type HostBackend =
	| { readonly kind: "none" }
	| { readonly kind: "one" | "moved"; readonly profileId: string }
	| { readonly kind: "shared"; readonly twinHostId: string }
	| { readonly kind: "ambiguous"; readonly profileIds: readonly string[] };

/** The profiles that are SSH Host `hostId`'s, by `profiles`, the whole
 * catalog: the one pinned for it, also while it still dials the address the
 * Host had then, and each whose backend is the Host's (`sshHostOfProfile`).
 * `hostBackend` picks the Host's backend from these. */
export function profilesOfHost(
	hostId: string,
	profiles: readonly ProfileHostEvidence[],
	hosts: readonly SshHostConfig[],
): readonly ProfileHostEvidence[] {
	return profiles.filter(
		(profile) =>
			linkedHostId(profile) === hostId ||
			sshHostOfProfile(profile, profiles, hosts)?.id === hostId,
	);
}

/** What runs on SSH Host `hostId`, by `profiles`, the whole catalog. The
 * one answer New agent, Settings → Backends and removing a Host act on. */
export function hostBackend(
	hostId: string,
	profiles: readonly ProfileHostEvidence[],
	hosts: readonly SshHostConfig[],
): HostBackend {
	const own = profilesOfHost(hostId, profiles, hosts);
	const pinned = own.find((profile) => linkedHostId(profile) === hostId);
	if (pinned)
		return {
			kind: pinnedForHost(pinned, hosts) ? "one" : "moved",
			profileId: pinned.id,
		};
	if (own.length === 0) {
		const twin = twinOnBackend(hostId, profiles, hosts);
		return twin ? { kind: "shared", twinHostId: twin.id } : { kind: "none" };
	}
	return own.length === 1
		? { kind: "one", profileId: own[0].id }
		: { kind: "ambiguous", profileIds: own.map((profile) => profile.id) };
}

/** Another registered Host at SSH Host `hostId`'s address, when a backend
 * runs there. */
function twinOnBackend(
	hostId: string,
	profiles: readonly ProfileHostEvidence[],
	hosts: readonly SshHostConfig[],
): SshHostConfig | undefined {
	const host = hosts.find((candidate) => candidate.id === hostId);
	const backend =
		host && profiles.find(({ target }) => reachesSshHost(target, host));
	return (
		backend &&
		hosts.find(
			(candidate) =>
				candidate.id !== hostId && reachesSshHost(backend.target, candidate),
		)
	);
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
	if (linkedHostId(profile) !== undefined) return pinnedForHost(profile, hosts);
	const host = presentedHost(profile.target, hosts);
	return host &&
		!profiles.some((other) => pinnedForHost(other, [host]) !== undefined)
		? host
		: undefined;
}

/** The registered SSH Host of each of `profiles` that has one
 * (`sshHostOfProfile`), by the profile's ID. */
export function sshHostIdsByProfile(
	profiles: readonly ProfileHostEvidence[],
	hosts: readonly SshHostConfig[],
): ReadonlyMap<string, string> {
	return new Map(
		profiles.flatMap((profile) => {
			const host = sshHostOfProfile(profile, profiles, hosts);
			return host ? [[profile.id, host.id] as const] : [];
		}),
	);
}

/** The Host a list names `profile`'s backend after: the one whose only backend
 * it is. Of several profiles that reach one Host, none stands for it. */
export function hostNamedByBackend(
	profile: ProfileHostEvidence,
	profiles: readonly DureBackendProfileSummary[],
	hosts: readonly SshHostConfig[],
): SshHostConfig | undefined {
	const host = sshHostOfProfile(profile, profiles, hosts);
	return host && hostBackend(host.id, profiles, hosts).kind === "one"
		? host
		: undefined;
}

/** The Host `profile` was pinned for, while their addresses agree. */
function pinnedForHost(
	profile: ProfileHostEvidence,
	hosts: readonly SshHostConfig[],
): SshHostConfig | undefined {
	const hostId = linkedHostId(profile);
	return hosts.find(
		(host) => host.id === hostId && reachesSshHost(profile.target, host),
	);
}

/** `route`, when its runs are shown on `hostId`. The catalog that chose the
 * profile and the route are read one after the other, so a link rewritten in
 * between can name another Host by then: nothing starts on such a route. */
function shownOnHost(
	route: DureBackendRouteAuthorityV1,
	hostId: string,
	hosts: readonly SshHostConfig[],
): DureBackendRouteAuthorityV1 {
	resolveExactDureBackendSshHost(route, hostId, hosts, () => {
		throw new DureBackendRequestError(
			"backend_transport_authority_changed",
			t("ipc.dureBackend.generationChanged"),
			{ kind: "authority_changed" },
		);
	});
	return route;
}

/** The route of the one backend profile that serves a registered SSH Host
 * (`hostBackend`). Undefined when none does, or several profiles pinned
 * before Hosts were recorded reach it and none was chosen. Rejects when the
 * Host's profile can't be used, also when it was pinned for the Host's
 * earlier address, and when the backend there is another Host's at its
 * address, so that a Host whose backend needs attention never reads as a
 * Host without a backend. */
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
			return shownOnHost(await runtime.resolve(backend.profileId), hostId, hosts);
		case "moved":
			throw Object.assign(
				new Error("the Host's backend profile dials the Host's earlier address"),
				{ code: HOST_BACKEND_MOVED_CODE },
			);
		case "shared":
			throw Object.assign(
				new Error("the backend at this Host's address is not set up for it"),
				{ code: HOST_BACKEND_SHARED_CODE },
			);
		default:
			return undefined;
	}
}
