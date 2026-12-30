/**
 * What this window reads about the logins an agent can go to, for a phone: the
 * account sheet's (`sessionAccountBridge`) and, for the same agent seen as on
 * another provider, those it can go on with there (`providerMoveBridge`).
 */

import {
	agentLoginBackendProfileId,
	appAccountChoices,
	registryLoginChoices,
	signedInOnlyRegistry,
} from "@/lib/agents/agentAccountChoices";
import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import { agentTargetBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { AgentRuntimeTarget } from "@/lib/agents/agentRuntimeTransitionTarget";
import type { AccountChoices } from "@/lib/agents/registeredLoginAccounts";
import {
	projectAccountsSetTag,
	sessionAccountChoices,
	sessionAccountUsageObservable,
} from "@/lib/hub/sessionAccount";
import type { SessionAccountChoiceReply } from "@/lib/hub/sessionAccountWire";
import type { UsageRecentReport } from "@/lib/ipc";
import type { RecoverySettingsSnapshot } from "@/lib/ipc/dureAccountRecovery";
import type { ProjectAccountsGetResultV1 } from "@/lib/ipc/dureProjectAccounts";
import type { AccountProfile, Agent, Project, Provider } from "@/types";

export interface SessionAccountReadPorts {
	readonly agentForSession: (sessionId: string) => Agent | undefined;
	readonly sessionIdOf: (agent: Agent) => string | undefined;
	/** The same agent even after its session changes. */
	readonly agentById: (target: AgentRuntimeTarget) => Agent | undefined;
	readonly accounts: () => readonly AccountProfile[];
	/** The projects whose hosts name the backend a session runs on. */
	readonly projects: () => readonly Project[];
	/** The shared usage snapshot the selector reads for a provider's
	 * accounts. Usage is advisory: a rejection only leaves the readings out. */
	readonly usage: (provider: Provider) => Promise<UsageRecentReport>;
	/** One backend's registry for a provider (`provider_recovery.get`): the
	 * logins registered there, those it ran an Agent on (null from a backend
	 * that predates the list), what it calls each and, when `observeLogins`,
	 * what it observed of each on its host. Advisory like usage. */
	readonly registry: (
		backendProfileId: string,
		provider: Provider,
		observeLogins: boolean,
	) => Promise<
		Pick<
			RecoverySettingsSnapshot,
			| "profiles"
			| "policy"
			| "agentRan"
			| "logins"
			| "names"
			| "defaultProviderIdentity"
		>
	>;
	/** Per-project allowed account set on the hosting backend, when supported.
	 * Advisory on list reads; verified fresh before any confirmed phone
	 * outside-project switch (#4643 Step B). */
	readonly projectAccounts?: (
		backendProfileId: string,
		projectId: string,
	) => Promise<ProjectAccountsGetResultV1 | null>;
}

export function createSessionAccountReads(
	ports: SessionAccountReadPorts,
	now: () => number,
	canConfirmOutsideProject: boolean,
) {
	function targetOf(agent: Agent): AgentRuntimeTarget {
		return { agentId: agent.id, backendProfileId: agentTargetBackendProfileId(agent, ports.projects()) };
	}

	function projectOf(agent: Agent) {
		return ports
			.projects()
			.find((project) => project.id === agent.projectId);
	}

	/** The registry of the backend that hosts the session, observed when
	 * `observe` and the backend is a remote one; null when no backend hosts
	 * it, it cannot say, or not by `until`. */
	async function readRegistry(agent: Agent, until: number, observe: boolean) {
		const project = projectOf(agent);
		const backendProfileId = agentRuntimeTransitionBackendProfileId(
			agent,
			project,
		);
		if (!backendProfileId) return null;
		const observesHere =
			agentLoginBackendProfileId(agent, project) !== undefined ||
			project?.kind !== "ssh";
		const read = ports
			.registry(backendProfileId, agent.provider, observe && observesHere)
			.catch(() => null);
		return (await watch(read, until)) ?? null;
	}

	/** The remote backend whose logins the session's account moves take,
	 * or undefined when they are this computer's accounts. */
	function remoteBackendOf(agent: Agent) {
		return agentLoginBackendProfileId(agent, projectOf(agent));
	}

	/** The selector's pool (`agentAccountChoices`): null when the session's
	 * logins are a remote backend's and it did not answer, since no list can
	 * then say which login the session is on. */
	function poolOf(
		agent: Agent,
		registry: Awaited<ReturnType<typeof readRegistry>>,
	): AccountChoices | null {
		if (remoteBackendOf(agent) === undefined) {
			const here = projectOf(agent)?.kind !== "ssh";
			return appAccountChoices(
				agent.provider,
				ports.accounts(),
				here ? signedInOnlyRegistry(registry ?? undefined) : undefined,
			);
		}
		return registry && registryLoginChoices(agent.provider, registry);
	}

	async function readProjectAccountsFor(agent: Agent, until: number) {
		if (!ports.projectAccounts || !agent.projectId) return null;
		const project = projectOf(agent);
		const backendProfileId = agentRuntimeTransitionBackendProfileId(
			agent,
			project,
		);
		if (!backendProfileId) return null;
		const projectName = project?.name || agent.projectId;
		const read = ports
			.projectAccounts(backendProfileId, agent.projectId)
			.then((res) =>
				res?.restricted || (res?.keptLogins && project?.name)
					? {
							projectId: res.projectId,
							projectName,
							restricted: res.restricted,
							accounts: res.accounts,
							keptLogins: res.keptLogins,
							setTag: projectAccountsSetTag(res),
							canConfirmOutsideProject,
						}
					: null,
			)
			.catch(() => null);
		return (await watch(read, until)) ?? null;
	}

	/** The choices with the registry they came from; null when a remote
	 * backend didn't say which logins it has. */
	async function read(agent: Agent, until: number, ofAnotherProvider = false) {
		const [usage, registry, projectAccounts] = await Promise.all([
			remoteBackendOf(agent) === undefined &&
			sessionAccountUsageObservable(agent, ports.projects())
				? ports.usage(agent.provider).catch(() => null)
				: null,
			readRegistry(agent, until, true),
			readProjectAccountsFor(agent, until),
		]);
		const pool = poolOf(agent, registry);
		if (!pool) return null;
		return {
			registry,
			choices: sessionAccountChoices(agent, pool, {
				usage,
				nowSec: now() / 1000,
				agentRan: registry?.agentRan ?? null,
				defaultProviderIdentity: registry?.defaultProviderIdentity,
				ofAnotherProvider,
				projectAccounts,
			}),
		};
	}

	async function choices(
		agent: Agent | undefined,
		until: number,
	): Promise<SessionAccountChoiceReply[] | null> {
		return agent ? ((await read(agent, until))?.choices ?? null) : [];
	}

	async function watch<T>(
		settled: Promise<T>,
		until: number,
	): Promise<T | undefined> {
		let timer: ReturnType<typeof setTimeout> | undefined;
		const stopped = new Promise<undefined>((resolve) => {
			timer = setTimeout(() => resolve(undefined), Math.max(0, until - now()));
		});
		try {
			return await Promise.race([settled, stopped]);
		} finally {
			clearTimeout(timer);
		}
	}

	return { targetOf, projectOf, readRegistry, remoteBackendOf, poolOf, read, choices, watch };
}
