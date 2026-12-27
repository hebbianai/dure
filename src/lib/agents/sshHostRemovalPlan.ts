import {
	agentHostProfileId,
	agentLocation,
} from "@/lib/agents/agentHostReferences";
import {
	captureSshHostRemovalScope,
	type SshHostRemovalScopeSnapshot,
} from "@/lib/agents/sshHostRemovalScope";
import { removeDureBackendProfile } from "@/lib/ipc/dureBackendActions";
import {
	backendProfileIds,
	type HostBackend,
	hostBackend,
	hostNamedByBackend,
	listDureBackendProfilesIfAny,
	type ProfileHostEvidence,
	profilesOfHost,
} from "@/lib/ipc/dureBackendProfiles";
import { t } from "@/lib/i18n";
import { readClientLinkConsents } from "@/lib/ipc/dureClientLinkConsents";
import { asRecord } from "@/lib/payloadGuards";
import { recheckBackends } from "@/lib/platform/backendCompatibilityStore";
import { hostsCanHaveBackends } from "@/lib/platform/backendHostRows";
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

/** The catalog a removal goes by. A failed read is an Error that says why, so
 * that the message about the Host that was kept can. So is one that did not
 * read a profile's link: its address alone may name another Host (#4302). */
async function removalProfiles(again = true): Promise<readonly ProfileHostEvidence[]> {
	let profiles: readonly ProfileHostEvidence[];
	try {
		profiles = await listDureBackendProfilesIfAny();
	} catch (error) {
		const failure = asRecord(error);
		if (failure?.code === "backend_transport_profile_unreadable")
			throw new Error(t("ssh.removeHost.profilesUnread"));
		if (error instanceof Error) throw error;
		const reason = failure?.message;
		throw new Error(typeof reason === "string" ? reason : String(error));
	}
	if (!profiles.some(({ hostLinkUnread }) => hostLinkUnread)) return profiles;
	// The CLI may have been writing the links just then: read them once more.
	if (again) return removalProfiles(false);
	throw new Error(t("ssh.removeHost.linksUnread"));
}

/** Plans the removal a person is asked to confirm. This computer's catalog is
 * read only while it alone can say which server an Agent is on. Rejects while
 * it can't be read then: the plan would leave such an Agent out unsaid. */
export async function readSshHostRemovalPlan(
	hostId: string,
): Promise<SshHostRemovalPlan> {
	const { agents, projects } = useStore.getState();
	const unplaced = agents.some(
		(agent) => agentHostProfileId(agent, projects) !== undefined,
	);
	return planSshHostRemoval(
		hostId,
		unplaced ? await removalProfiles() : undefined,
	);
}

/** Refuses `plan` unless the catalog still says of the Host what it said when
 * the person was asked: the Agents in it by their backend profile alone are on
 * the Host, and no other profile became the Host's, whose Agents nobody was
 * asked about. A plan made without the catalog has none to go by: its scope
 * matches only while no Agent needs one. Rejects for every plan while the
 * catalog can't be read, since the removal deletes a profile by it too. */
export async function assertSshHostRemovalBackends(
	plan: SshHostRemovalPlan,
): Promise<void> {
	const { agents, backendProfileIds, projects } = plan.scope;
	// The Windows app has no backend profiles, and no command that reads them.
	if (!backendProfileIds && !hostsCanHaveBackends()) return;
	const profiles = await removalProfiles();
	if (!backendProfileIds) return;
	const current = new Set(
		profilesOfHost(
			plan.hostId,
			profiles,
			useStore.getState().sshHosts,
		).map(({ id }) => id),
	);
	const unchanged =
		[...current].every((id) => backendProfileIds.includes(id)) &&
		agents.every(
			(agent) =>
				agentLocation(agent, projects) !== undefined ||
				(agent.backendProfileId !== undefined &&
					current.has(agent.backendProfileId)),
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
			await removalProfiles(),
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

/** The other rows of its backend (`together`) stay switched off without it. */
function forgetCommandMessagesOff(profileId: string, together: ReadonlySet<string>) {
	const { notifyPrefs, setNotifyPrefs } = useStore.getState();
	const off = notifyPrefs.commandMessagesOff;
	if (!off.some((id) => together.has(id))) return;
	const left = new Set([...off, ...together]);
	left.delete(profileId);
	setNotifyPrefs({ commandMessagesOff: [...left] });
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
	const together = backendProfileIds(
		profileId,
		await listDureBackendProfilesIfAny().catch(() => []),
	);
	const outcome = await removeDureBackendProfile(profileId);
	if (outcome.kind !== "refused" || outcome.code === "backend_profiles_selection_not_found")
		forgetCommandMessagesOff(profileId, together);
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
