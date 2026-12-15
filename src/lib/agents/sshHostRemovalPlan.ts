import { agentReferencesHost } from "@/lib/agents/agentHostReferences";
import {
	captureSshHostRemovalScope,
	type SshHostRemovalScopeSnapshot,
} from "@/lib/agents/sshHostRemovalScope";
import { removeDureBackendProfile } from "@/lib/ipc/dureBackendActions";
import {
	type HostBackend,
	hostBackend,
	listDureBackendProfilesIfAny,
} from "@/lib/ipc/dureBackendProfiles";
import { recheckBackends } from "@/lib/platform/backendCompatibilityStore";
import { classifyTerminalPaneHost } from "@/lib/terminal/paneHostIdentity";
import { desktopLayoutSnapshot } from "@/lib/workspace/desktop/desktopLifecycle";
import {
	type TerminalSessionRef,
	terminalSessionsFromLayout,
} from "@/lib/workspace/layout/terminalSessionRefs";
import { panelsFromLayout } from "@/lib/workspace/layout/layoutLifecycle";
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

export function planSshHostRemoval(hostId: string): SshHostRemovalPlan {
	const state = useStore.getState();
	const scope = captureSshHostRemovalScope(hostId, state);
	const projects = state.projects.filter(
		(project) => project.sshHostId === hostId,
	);
	const projectIds = new Set(projects.map((project) => project.id));
	const agents = state.agents.filter(
		(agent) =>
			projectIds.has(agent.projectId) || agentReferencesHost(agent, hostId),
	);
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
		projectIds: [...projectIds],
		agents,
		panes,
	};
}

/** The profile that is SSH Host `hostId`'s backend, as this computer's
 * catalog says now, or none, also when it can't be read or several reach the
 * Host and none was chosen. Of a backend at an address another Host shares,
 * only one pinned for this Host. `host` stands in for the Host once it is
 * gone. */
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
	return backend.kind === "one" ||
		backend.kind === "moved" ||
		(backend.kind === "shared" && backend.pinned)
		? backend.profileId
		: undefined;
}

/** Whether SSH Host `hostId` has a backend profile on this computer, which
 * removing the Host takes out; the backend keeps running on the host. */
export async function sshHostHasBackendProfile(hostId: string): Promise<boolean> {
	const host = useStore.getState().sshHosts.find((candidate) => candidate.id === hostId);
	return (await hostBackendProfileId(hostId, host)) !== undefined;
}

/** Takes the removed Host's backend profile out of this computer's backend
 * profiles, with its link to the Host, as the catalog says now; the backend
 * on the host keeps running. Answers the CLI's refusal, or nothing when it
 * went, was gone already or there was none. */
export async function forgetSshHostBackendProfile(
	plan: SshHostRemovalPlan,
): Promise<{ readonly code: string; readonly message: string } | undefined> {
	const profileId = await hostBackendProfileId(plan.hostId, plan.scope.host);
	if (profileId === undefined) return undefined;
	const outcome = await removeDureBackendProfile(profileId);
	recheckBackends();
	return outcome.kind === "refused" &&
		outcome.code !== "backend_profiles_selection_not_found"
		? { ...outcome, message: `${profileId}: ${outcome.message || outcome.code}` }
		: undefined;
}
