import { agentLocation } from "@/lib/agents/agentHostReferences";
import {
	captureSshHostRemovalScope,
	type SshHostRemovalScopeSnapshot,
} from "@/lib/agents/sshHostRemovalScope";
import { removeDureBackendProfile } from "@/lib/ipc/dureBackendActions";
import {
	type HostBackend,
	hostBackend,
	hostNamedByBackend,
	listDureBackendProfilesIfAny,
	type ProfileHostEvidence,
	sshHostIdsByProfile,
} from "@/lib/ipc/dureBackendProfiles";
import { readClientLinkConsents } from "@/lib/ipc/dureClientLinkConsents";
import { recheckBackends } from "@/lib/platform/backendCompatibilityStore";
import { messagesOnFor } from "@/lib/settings/backendRelays";
import {
	forgetMessagesStopped,
	noteMessagesStopped,
} from "@/lib/settings/stoppedMessages";
import { classifyTerminalPaneHost } from "@/lib/terminal/paneHostIdentity";
import { desktopLayoutSnapshot } from "@/lib/workspace/desktop/desktopLifecycle";
import {
	type TerminalSessionRef,
	terminalSessionsFromLayout,
} from "@/lib/workspace/layout/terminalSessionRefs";
import { panelsFromLayout } from "@/lib/workspace/layout/layoutLifecycle";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { useStore } from "@/store";
import type { Agent, SshHostConfig } from "@/types";

export interface SshHostRemovalPlan {
	hostId: string;
	scope: SshHostRemovalScopeSnapshot;
	projectIds: readonly string[];
	agents: readonly Agent[];
	panes: readonly {
		readonly spaceId: string;
		readonly panelId: string;
		readonly params: Readonly<Record<string, unknown>>;
		readonly sessions: readonly TerminalSessionRef[];
	}[];
}

/** Number of distinct runtime sessions covered by one Host-removal consent. */
export function sshHostRemovalSessionCount(plan: SshHostRemovalPlan): number {
	return new Set([
		...plan.agents.map((agent) => `${agent.sessionKind}\0${agent.sessionId}`),
		...plan.panes.flatMap((pane) =>
			pane.sessions.map((session) => `${session.kind}\0${session.sessionId}`),
		),
	]).size;
}

export function captureSshHostRemovalLayouts(): readonly {
	readonly spaceId: string;
	readonly layout: unknown;
}[] {
	const state = useStore.getState();
	const spaceIds = new Set([
		...state.spaces.map((space) => space.id),
		...Object.keys(state.layouts),
	]);
	return [...spaceIds].map((spaceId) => ({
		spaceId,
		layout: desktopLayoutSnapshot(spaceId),
	}));
}

/** Plans the removal a person is asked to confirm, with the Chat agents whose
 * server only this computer's catalog names. While it can't be read, they are
 * not in the plan. */
export async function readSshHostRemovalPlan(
	hostId: string,
): Promise<SshHostRemovalPlan> {
	const profiles = await listDureBackendProfilesIfAny().catch(() => []);
	return planSshHostRemoval(hostId, profiles);
}

/** Refuses `plan` unless the Agents in it by their backend profile alone are
 * still on its Host, as the catalog says now: a profile can be pinned for
 * another Host while the person is asked. */
export async function assertSshHostRemovalBackends(
	plan: SshHostRemovalPlan,
): Promise<void> {
	const byProfile = plan.scope.agents.filter(
		(agent) => agentLocation(agent, plan.scope.projects) === undefined,
	);
	if (byProfile.length === 0) return;
	const hostIds = sshHostIdsByProfile(
		await listDureBackendProfilesIfAny(),
		useStore.getState().sshHosts,
	);
	const unchanged = byProfile.every(
		({ backendProfileId }) =>
			backendProfileId !== undefined &&
			hostIds.get(backendProfileId) === plan.hostId,
	);
	if (!unchanged) {
		throw new PaneCommandError("pane_changed", "SSH host backend changed");
	}
}

export function planSshHostRemoval(
	hostId: string,
	profiles?: readonly ProfileHostEvidence[],
): SshHostRemovalPlan {
	const state = useStore.getState();
	const scope = captureSshHostRemovalScope(hostId, state, profiles);
	const agentIds = new Set(scope.agents.map((agent) => agent.id));
	const agents = state.agents.filter((agent) => agentIds.has(agent.id));
	const panes: SshHostRemovalPlan["panes"][number][] = [];

	for (const { spaceId, layout } of captureSshHostRemovalLayouts()) {
		for (const panel of panelsFromLayout(layout)) {
			if (classifyTerminalPaneHost(panel.params, hostId) !== "owned") continue;
			panes.push({
				spaceId,
				panelId: panel.id,
				params: structuredClone(panel.params),
				sessions: terminalSessionsFromLayout({
					panels: { [panel.id]: { params: panel.params } },
				}),
			});
		}
	}

	return {
		hostId,
		scope,
		projectIds: scope.projects.map((project) => project.id),
		agents,
		panes,
	};
}

/** The profile that is SSH Host `hostId`'s backend, as this computer's
 * catalog says now, or none, also when it can't be read, several reach the
 * Host and none was chosen, or the backend there is another Host's at its
 * address. `host` stands in for the Host once it is gone. */
async function hostBackendProfileId(
	hostId: string,
	host: SshHostConfig | undefined,
): Promise<string | undefined> {
	const hosts = useStore
		.getState()
		.sshHosts.filter((candidate) => candidate.id !== hostId);
	let backend: HostBackend;
	try {
		backend = hostBackend(
			hostId,
			await listDureBackendProfilesIfAny(),
			host ? [...hosts, host] : hosts,
		);
	} catch {
		return undefined;
	}
	return backend.kind === "one" || backend.kind === "moved"
		? backend.profileId
		: undefined;
}

/** Whether SSH Host `hostId` has a backend profile on this computer, which
 * removing the Host takes out; the backend keeps running on the host. */
export async function sshHostHasBackendProfile(hostId: string): Promise<boolean> {
	const host = useStore.getState().sshHosts.find((candidate) => candidate.id === hostId);
	return (await hostBackendProfileId(hostId, host)) !== undefined;
}

/** The other profiles of `profileId`'s backend, while messages from there are
 * on through it alone: they stop for all of them with it. Nothing while they
 * aren't, or when this computer's backend doesn't say. */
async function messagesStoppedWith(
	profileId: string,
): Promise<readonly string[] | undefined> {
	try {
		const { through, others } = messagesOnFor(
			profileId,
			await readClientLinkConsents(),
		);
		return through.length === 1 && through[0].profileId === profileId
			? others
			: undefined;
	} catch {
		return undefined;
	}
}

/** The names of the other Hosts that messages stop for too when SSH Host
 * `hostId` is removed, or nothing when its removal stops none. */
export async function messagesStoppedWithHost(
	hostId: string,
): Promise<readonly string[] | undefined> {
	const hosts = useStore.getState().sshHosts;
	const profileId = await hostBackendProfileId(
		hostId,
		hosts.find((candidate) => candidate.id === hostId),
	);
	const stopped =
		profileId === undefined ? undefined : await messagesStoppedWith(profileId);
	if (!stopped) return undefined;
	const profiles = await listDureBackendProfilesIfAny().catch(() => []);
	return stopped.map((other) => {
		const profile = profiles.find(({ id }) => id === other);
		return (
			(profile && hostNamedByBackend(profile, profiles, hosts))?.name ?? other
		);
	});
}

/** Takes the removed Host's backend profile out of this computer's backend
 * profiles, with its link to the Host, as the catalog says now; the backend
 * on the host keeps running. The rows of the other Hosts whose messages stop
 * with it say so from then on. Answers the CLI's refusal, or nothing when it
 * went, was gone already or there was none. */
export async function forgetSshHostBackendProfile(
	plan: SshHostRemovalPlan,
): Promise<{ readonly code: string; readonly message: string } | undefined> {
	const profileId = await hostBackendProfileId(plan.hostId, plan.scope.host);
	if (profileId === undefined) return undefined;
	const stopped = await messagesStoppedWith(profileId);
	const outcome = await removeDureBackendProfile(profileId);
	if (outcome.kind !== "refused") {
		forgetMessagesStopped([profileId]);
		if (stopped)
			noteMessagesStopped(stopped, plan.scope.host?.name ?? profileId);
	}
	recheckBackends();
	return outcome.kind === "refused" &&
		outcome.code !== "backend_profiles_selection_not_found"
		? { ...outcome, message: `${profileId}: ${outcome.message || outcome.code}` }
		: undefined;
}
