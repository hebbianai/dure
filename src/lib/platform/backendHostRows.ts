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
	hostBackend,
	sshHostOfProfile,
} from "@/lib/ipc/dureBackendProfiles";
import {
	type BackendStatus,
	backendsByAttention,
} from "@/lib/platform/backendStatus";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";
import type { SshHostConfig } from "@/types";

/** Whether this app can reach a Host's backend: the Windows app has no
 * backend profile client yet, so it lists no Host to set one up on. */
export function hostsCanHaveBackends(
	platform = detectDesktopPlatform(),
): boolean {
	return platform !== "windows";
}

/** This computer's backend profiles, as the page read them. Until they are
 * read no Host is said to have no backend. */
export type BackendCatalog =
	| { readonly kind: "reading" | "unreadable" }
	| {
			readonly kind: "read";
			readonly profiles: readonly DureBackendProfileSummary[];
	  };

/** A Host row's offer: Set up as backend profile `profileId`, saying when
 * the Host's backend was set up for its earlier address, or when several
 * profiles reach it and none was chosen; no Set up, and why, also where
 * another Host has its backend's address; or its backend is there and its
 * state not read yet. A Host that signs in with a password
 * can't have one: only this app holds the password, and the CLI and this
 * computer's backend reach a Host's backend without the app. */
export type HostSetup =
	| {
			readonly kind: "offer";
			readonly profileId: string;
			readonly note?: "moved" | "ambiguous";
	  }
	| { readonly kind: "blocked"; readonly reason: "password" | "unreadable" }
	/** Its backend dials an address another registered Host, `twin`, has. */
	| { readonly kind: "blocked"; readonly reason: "shared"; readonly twin: string }
	| { readonly kind: "checking" };

export type BackendHostRow =
	| {
			readonly kind: "backend";
			readonly backend: BackendStatus;
			/** The registered Host it is the backend of, if any. */
			readonly host: SshHostConfig | undefined;
			/** The other registered Host at its address, whose name the row
			 * gives: its agents can't be shown on one Host. */
			readonly sharedWith?: string;
	  }
	| {
			readonly kind: "host";
			readonly host: SshHostConfig;
			readonly setup: HostSetup;
	  };

/** The rows, in the order a person deals with them: backends by what they
 * need (`backendsByAttention`), then the Hosts without one by name.
 * `takenProfileIds` are the profile IDs this computer has besides the
 * catalog's, its own backend's among them. */
export function backendHostRows(
	backends: readonly BackendStatus[],
	catalog: BackendCatalog,
	hosts: readonly SshHostConfig[],
	takenProfileIds: readonly string[],
): BackendHostRow[] {
	const profiles = catalog.kind === "read" ? catalog.profiles : [];
	const backendOf = (host: SshHostConfig) =>
		hostBackend(host.id, profiles, hosts);
	const nameOf = (hostId: string) =>
		hosts.find(({ id }) => id === hostId)?.name ?? hostId;
	const backendRows = backendsByAttention(backends).map(
		(backend): BackendHostRow => {
			const profile = profiles.find(({ id }) => id === backend.profileId);
			const host = profile && sshHostOfProfile(profile, profiles, hosts);
			const answer = host && backendOf(host);
			// A Host with a backend has one row: the backend's, also where
			// another Host has its address.
			if (answer?.kind === "shared" && answer.pinned)
				return {
					kind: "backend",
					backend,
					host,
					sharedWith: nameOf(answer.twinHostId),
				};
			return {
				kind: "backend",
				backend,
				host: answer?.kind === "one" ? host : undefined,
			};
		},
	);
	if (catalog.kind === "reading") return backendRows;
	const listed = new Set(backends.map(({ profileId }) => profileId));
	const taken = [
		...takenProfileIds,
		...profiles.map(({ id }) => id),
		...listed,
	];
	const row = (host: SshHostConfig, setup: HostSetup): BackendHostRow => ({
		kind: "host",
		host,
		setup,
	});
	const hostRows = [...hosts]
		.sort((left, right) => left.name.localeCompare(right.name))
		.flatMap((host): BackendHostRow[] => {
			if (catalog.kind === "unreadable")
				return [row(host, { kind: "blocked", reason: "unreadable" })];
			const backend = backendOf(host);
			if (backend.kind === "shared")
				return backend.pinned && listed.has(backend.profileId)
					? []
					: [
							row(host, {
								kind: "blocked",
								reason: "shared",
								twin: nameOf(backend.twinHostId),
							}),
						];
			if (backend.kind === "one")
				return listed.has(backend.profileId)
					? []
					: [row(host, { kind: "checking" })];
			if (host.auth === "password")
				return [row(host, { kind: "blocked", reason: "password" })];
			const profileId = uniqueAgentName(
				canonicalAgentNameCandidate(host.name) ??
					canonicalAgentNameCandidate(host.host) ??
					"host",
				taken,
			);
			taken.push(profileId);
			return [
				row(host, {
					kind: "offer",
					profileId,
					...(backend.kind === "none" ? {} : { note: backend.kind }),
				}),
			];
		});
	return [...backendRows, ...hostRows];
}
