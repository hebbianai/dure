// The rows of Settings → Backends (#1949): every SSH backend this app reaches,
// named after the Host it is the backend of, then every registered SSH Host
// that has none, with whether this app can set one up there. Which Host has
// which backend is the catalog's answer (`hostBackend`), the one New agent
// and removing a Host act on; how each backend stands is the watch's.

import {
	canonicalAgentNameCandidate,
	uniqueAgentName,
} from "@/lib/agents/agentName";
import {
	type DureBackendProfileSummary,
	type HostBackend,
	hostBackend,
	hostNamedByBackend,
} from "@/lib/ipc/dureBackendProfiles";
import {
	type BackendStatus,
	backendsByAttention,
} from "@/lib/platform/backendStatus";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import type { SshHostConfig } from "@/types";

/** Why no backend can be set up on a Host. One that signs in with a password
 * can't have one: only this app holds the password, and the CLI and this
 * computer's backend reach a Host's backend without the app. On Windows
 * neither follows an SSH config alias. */
export function whyNoBackend(
	host: Pick<SshHostConfig, "auth" | "followsSshConfig">,
	platform = detectDesktopPlatform(),
): "password" | "ssh_config" | undefined {
	if (host.auth === "password") return "password";
	return platform === "windows" && host.followsSshConfig
		? "ssh_config"
		: undefined;
}

/** This computer's backend profiles, as the page read them. Until they are
 * read no Host is said to have no backend. */
export type BackendCatalog =
	| { readonly kind: "reading" | "unreadable" }
	| {
			readonly kind: "read";
			readonly profiles: readonly DureBackendProfileSummary[];
	  };

/** What a Host whose backend must be set up again, or here too, is told: its
 * server has none any more; it was set up for the Host's earlier address; several profiles reach it and
 * none was chosen; or the backend there isn't set up for this Host, and
 * `twin`, another Host, has the same address. */
export type HostSetupNote =
	| { readonly reason: "gone" | "moved" | "ambiguous" }
	| { readonly reason: "shared"; readonly twin: string };

/** A Host row's offer: Set up as backend profile `profileId`, with what it is
 * told first; no Set up, and why, with the profile of the backend it had, if
 * that is gone; or its backend is there and its state not read yet. */
export type HostSetup =
	| {
			readonly kind: "offer";
			readonly profileId: string;
			readonly note?: HostSetupNote;
	  }
	| {
			readonly kind: "blocked";
			readonly reason: "password" | "ssh_config" | "unreadable";
			readonly profileId?: string;
	  }
	| { readonly kind: "checking" };

export type BackendHostRow =
	| {
			readonly kind: "backend";
			readonly backend: BackendStatus;
			/** The registered Host it is the backend of, if any. */
			readonly host: SshHostConfig | undefined;
	  }
	| {
			readonly kind: "host";
			readonly host: SshHostConfig;
			readonly setup: HostSetup;
	  };

/** The profile of a row's backend, which for a Host's row is gone from its
 * server or not set up yet. */
export const rowProfileId = (row: BackendHostRow): string | undefined =>
	row.kind === "backend"
		? row.backend.profileId
		: row.setup.kind === "checking"
			? undefined
			: row.setup.profileId;

/** What a backend reads as from its install until it is pinned. */
const UNANSWERED: ReadonlySet<BackendStatus["kind"]> = new Set([
	"checking",
	"unreachable",
	"replaced",
]);

/** The rows, in the order a person deals with them: backends by what they
 * need (`backendsByAttention`), then the Hosts without one by name. A Host
 * whose backend is gone stands among the first with Set up, as the profile it
 * has, which a set-up there pins again; it keeps that row while the set-up
 * runs (`settingUp`), until its backend answers.
 * `takenProfileIds` are the profile IDs this computer has besides the
 * catalog's, its own backend's among them. */
export function backendHostRows(
	backends: readonly BackendStatus[],
	catalog: BackendCatalog,
	hosts: readonly SshHostConfig[],
	takenProfileIds: readonly string[],
	settingUp: (hostId: string) => boolean = () => false,
): BackendHostRow[] {
	const profiles = catalog.kind === "read" ? catalog.profiles : [];
	const backendOf = (host: SshHostConfig) =>
		hostBackend(host.id, profiles, hosts);
	const noteOf = (backend: HostBackend): HostSetupNote | undefined => {
		switch (backend.kind) {
			case "moved":
			case "ambiguous":
				return { reason: backend.kind };
			case "shared": {
				const twin = hosts.find(({ id }) => id === backend.twinHostId);
				return { reason: "shared", twin: twin?.name ?? backend.twinHostId };
			}
			default:
				return undefined;
		}
	};
	const row = (host: SshHostConfig, setup: HostSetup): BackendHostRow => ({
		kind: "host",
		host,
		setup,
	});
	const backendRows = backendsByAttention(backends).map(
		(backend): BackendHostRow => {
			const profile = profiles.find(({ id }) => id === backend.profileId);
			const host = profile && hostNamedByBackend(profile, profiles, hosts);
			const offersSetup =
				backend.kind === "gone" ||
				(UNANSWERED.has(backend.kind) && host && settingUp(host.id));
			if (!offersSetup || !host) return { kind: "backend", backend, host };
			const { profileId } = backend;
			const reason = whyNoBackend(host);
			return row(
				host,
				reason
					? { kind: "blocked", reason, profileId }
					: { kind: "offer", profileId, note: { reason: "gone" } },
			);
		},
	);
	if (catalog.kind === "reading") return backendRows;
	const listed = new Set(backends.map(({ profileId }) => profileId));
	const taken = [
		...takenProfileIds,
		...profiles.map(({ id }) => id),
		...listed,
	];
	const hostRows = [...hosts]
		.sort((left, right) => left.name.localeCompare(right.name))
		.flatMap((host): BackendHostRow[] => {
			if (catalog.kind === "unreadable")
				return [row(host, { kind: "blocked", reason: "unreadable" })];
			const backend = backendOf(host);
			if (backend.kind === "one")
				return listed.has(backend.profileId)
					? []
					: [row(host, { kind: "checking" })];
			const reason = whyNoBackend(host);
			if (reason) return [row(host, { kind: "blocked", reason })];
			const profileId = uniqueAgentName(
				canonicalAgentNameCandidate(host.name) ??
					canonicalAgentNameCandidate(host.host) ??
					"host",
				taken,
			);
			taken.push(profileId);
			const note = noteOf(backend);
			return [
				row(host, { kind: "offer", profileId, ...(note && { note }) }),
			];
		});
	return [...backendRows, ...hostRows];
}
