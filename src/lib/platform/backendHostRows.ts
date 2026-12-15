// The rows of Settings → Backends (#1949): every SSH backend this app reaches,
// named after the Host it is the backend of, then every registered SSH Host
// that has none, with whether this app can set one up there.

import { sshHostOfProfile } from "@/lib/ipc/dureBackendProfiles";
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

/** Whether a Host without a backend can have one set up from this app: as
 * backend profile `profileId`, or not, and why. A Host that signs in with a
 * password can't: only this app holds the password, and the CLI and this
 * computer's backend reach a Host's backend without the app. */
export type HostSetup =
	| { readonly profileId: string }
	| { readonly blocked: "password" };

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

/** The rows, in the order a person deals with them: backends by what they
 * need (`backendsByAttention`), then the Hosts without one by name.
 * `takenProfileIds` are every profile ID this computer has, its own
 * backend's among them. */
export function backendHostRows(
	backends: readonly BackendStatus[],
	hosts: readonly SshHostConfig[],
	takenProfileIds: readonly string[],
): BackendHostRow[] {
	const evidence = backends.map((backend) => backend.profile);
	const served = new Set<string>();
	const backendRows = backendsByAttention(backends).map(
		(backend): BackendHostRow => {
			const host = sshHostOfProfile(backend.profile, evidence, hosts);
			if (host) served.add(host.id);
			return { kind: "backend", backend, host };
		},
	);
	const taken = new Set(takenProfileIds);
	const hostRows = [...hosts]
		.filter((host) => !served.has(host.id))
		.sort((left, right) => left.name.localeCompare(right.name))
		.map((host): BackendHostRow => {
			if (host.auth === "password")
				return { kind: "host", host, setup: { blocked: "password" } };
			const profileId = backendProfileIdFor(host, taken);
			taken.add(profileId);
			return { kind: "host", host, setup: { profileId } };
		});
	return [...backendRows, ...hostRows];
}

/** The profile whose backend SSH Host `hostId` has, if any: the one its
 * Host's row shows. */
export function hostBackendProfileId(
	hostId: string,
	backends: readonly BackendStatus[],
	hosts: readonly SshHostConfig[],
): string | undefined {
	const evidence = backends.map((backend) => backend.profile);
	return backends.find(
		(backend) => sshHostOfProfile(backend.profile, evidence, hosts)?.id === hostId,
	)?.profileId;
}

const MAX_PROFILE_ID = 64;

/** A backend profile ID for `host` that none of `taken` has: its name as a
 * slug (lowercase letters, digits, `.`, `_` and `-`, starting and ending with
 * a letter or digit), with `-2`, `-3`… where that is taken. The CLI's
 * `--backend` takes it. */
function backendProfileIdFor(
	host: Pick<SshHostConfig, "name" | "host">,
	taken: ReadonlySet<string>,
): string {
	const slug = (text: string) =>
		text
			.normalize("NFKD")
			// Accents go; their letters stay.
			.replace(/\p{M}/gu, "")
			.toLowerCase()
			.replace(/[^a-z0-9._-]+/g, "-")
			.replace(/[-._]{2,}/g, "-")
			.replace(/^[^a-z0-9]+/, "")
			.slice(0, MAX_PROFILE_ID - 4)
			.replace(/[^a-z0-9]+$/, "");
	const base = slug(host.name) || slug(host.host) || "host";
	if (!taken.has(base)) return base;
	for (let suffix = 2; ; suffix += 1) {
		const candidate = `${base}-${suffix}`;
		if (!taken.has(candidate)) return candidate;
	}
}
