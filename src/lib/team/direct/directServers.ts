// Which backends' conversations are in the person's list (#2825).
import { resolveBackendPresentationSshHost } from "@/lib/cli/backendPresentationTarget";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { sameSshAddress } from "@/lib/ssh/sshAddress";
import type { DirectSource } from "@/lib/team/direct/directConversations";
import type { SshHostConfig } from "@/types";

interface DirectServersFacts {
	/** The backends an agent of this app runs on (`noticeProfiles`). */
	used: ReadonlySet<string>;
	/** Those whose conversations were shown before. */
	remembered: readonly string[];
	/** Every backend this app has a connection to. */
	profiles: readonly Pick<DureBackendProfileSummary, "id" | "target">[];
	hosts: readonly SshHostConfig[];
}

type SshTarget = Extract<DureBackendProfileSummary["target"], { source: "ssh" }>;

/** The person's name for the server at `target`; its address when no Host
 * here is that server. */
export function serverName(target: SshTarget, hosts: readonly SshHostConfig[]): string {
	try {
		return resolveBackendPresentationSshHost(target, hosts, (code) => {
			throw new Error(code);
		}).name;
	} catch {
		return target.remote.host;
	}
}

/** This computer first, then each server once: one that two profiles reach is
 * asked through the one its agents run on. By the address each dials, never
 * by what a server says of itself. */
export function directSources({ used, remembered, profiles, hosts }: DirectServersFacts): DirectSource[] {
	const known = new Map(profiles.map(({ id, target }) => [id, target]));
	const servers: { profile: string; target: SshTarget }[] = [];
	for (const profile of new Set([...used, ...remembered])) {
		const target = known.get(profile);
		if (profile === LOCAL_BACKEND_PROFILE || target?.source !== "ssh") continue;
		if (!servers.some((server) => sameSshAddress(server.target.remote, target.remote))) servers.push({ profile, target });
	}
	return [
		{ profile: LOCAL_BACKEND_PROFILE },
		...servers.map(({ profile, target }) => ({ profile, server: serverName(target, hosts) })),
	];
}
