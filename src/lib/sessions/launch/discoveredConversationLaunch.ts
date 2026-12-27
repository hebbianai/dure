import { nanoid } from "nanoid";
import { agentSshHostId } from "@/lib/agents/agentHostReferences";
import {
	buildInitialAgentRegistration,
	resolveAgentLaunchCredential,
} from "@/lib/agents/agentLaunchCredential";
import {
	launchAgentRegistrationEvidence,
	rollbackCreatedAgentRegistration,
} from "@/lib/agents/agentRegistrationRollback";
import {
	ProviderExplicitResumeUnsupportedError,
	providerSupportsExplicitResume,
} from "@/lib/agents/providers";
import { serverSignInNeeded } from "@/lib/agents/serverSignIn";
import { normalizeSlashPath } from "@/lib/files/paths";
import { t } from "@/lib/i18n";
import {
	isDureProviderConversationRefV1,
	LOCAL_BACKEND_PROFILE,
} from "@/lib/ipc/dureProtocolIdentity";
import {
	leaveStartRefusalOnPane,
	managedAgentAwaitsFirstStart,
} from "@/lib/sessions/launch/managedAgentFirstStart";
import {
	advanceRemoteManagedAgentRuntime,
	ensureRemoteManagedAgentRuntime,
} from "@/lib/sessions/launch/remoteManagedAgentRuntime";
import {
	launchPreparedManagedConversationPane,
	ManagedConversationAlreadyActiveError,
} from "@/lib/sessions/managed/managedConversationLaunch";
import { resolveManagedConversationOwnership } from "@/lib/sessions/managed/managedConversationOwnership";
import { admitManagedCreateRegistration } from "@/lib/sessions/managed/managedCreateRegistrationAdmission";
import { sameManagedCreateSource } from "@/lib/sessions/managed/managedCreateSourceCas";
import { openAgentPanel } from "@/lib/workspace/dock";
import { mountedDockviewEntries } from "@/lib/workspace/dock/dockRegistry";
import { navigateToPanel } from "@/lib/workspace/dock/panelFocusHandoff";
import { agentPaneLocations } from "@/lib/workspace/layout/agentPaneLocations";
import type { PanelPosition } from "@/lib/workspace/pane/panePlacement";
import { sshAgentLaunchFeatures } from "@/lib/settings/providerLaunchFeatures";
import { useStore } from "@/store";
import type { Agent, Project, Provider } from "@/types";

const REMOTE_BOOTSTRAP_GEOMETRY = { columns: 120, rows: 30 } as const;
const remoteLaunches = new Map<
	string,
	{
		cwd: string;
		workspaceRoot: string;
		promise: Promise<Agent>;
	}
>();

interface RemoteConversationState {
	agents: readonly Agent[];
	projects: readonly Project[];
}

function projectMoveUnsupported(): Error {
	return Object.assign(new Error(t("sessions.launch.projectMoveUnsupported")), {
		code: "conversation_project_move_unsupported",
	});
}

/** An existing owner may be resumed only in its registered working location.
 * Reusing its identity does not change the provider process's working folder. */
function assertConversationOwnerLocation(
	agent: Agent,
	input: { cwd: string; workspaceRoot: string; hostId?: string },
): void {
	const project = useStore
		.getState()
		.projects.find((candidate) => candidate.id === agent.projectId);
	if (
		!project ||
		normalizeSlashPath(agent.worktreePath) !== input.cwd ||
		normalizeSlashPath(project.path) !== input.workspaceRoot ||
		(project.kind === "ssh" ? project.sshHostId : undefined) !== input.hostId ||
		agentSshHostId(agent, [project]) !== input.hostId
	) {
		throw projectMoveUnsupported();
	}
}

function nextConversationName(
	agents: readonly Pick<Agent, "name" | "projectId">[],
	projectId: string,
	provider: Provider,
): string {
	const names = new Set(
		agents
			.filter((agent) => agent.projectId === projectId)
			.map((agent) => agent.name),
	);
	const base = `${provider}-resume`;
	let name = base;
	for (let suffix = 2; names.has(name); suffix += 1) name = `${base}-${suffix}`;
	return name;
}

function exactRemoteConversationOwner(
	state: RemoteConversationState,
	input: { provider: Provider; conversationId: string; hostId: string },
	excludeAgentId?: string,
): Agent | undefined {
	const candidates = state.agents.filter(
		(candidate) =>
			candidate.id !== excludeAgentId &&
			candidate.provider === input.provider &&
			candidate.conversationId?.trim() === input.conversationId &&
			agentSshHostId(candidate, state.projects) === input.hostId,
	);
	if (candidates.length > 1) {
		throw new Error("remote_conversation_owner_ambiguous");
	}
	return candidates[0];
}

async function resumeRemoteConversationOwner(
	agent: Agent,
	desktopId: string,
): Promise<Agent> {
	// A history action explicitly continues this create ledger. Client activity
	// cannot distinguish a live Host from a lost reply or an exited generation.
	// A Chat agent has no such ledger: its backend continues it from its pane.
	let refusal: unknown;
	const resumed =
		agent.interactionProfile?.kind === "structured_protocol"
			? agent
			: await advanceRemoteManagedAgentRuntime(
					agent,
					REMOTE_BOOTSTRAP_GEOMETRY,
				).then(
					(advanced) => advanced.agent,
					(cause: unknown) => {
						const signIn = serverSignInNeeded(cause);
						if (!signIn) throw cause;
						// The pane of one that ran before asks once it is resumed there.
						if (!managedAgentAwaitsFirstStart(agent)) throw new Error(signIn);
						refusal = cause;
						return agent;
					},
				);
	const state = useStore.getState();
	const existing = agentPaneLocations(
		state.layouts,
		mountedDockviewEntries(),
	).find((pane) => pane.agentId === resumed.id);
	if (existing) {
		navigateToPanel(existing.desktopId, existing.panelId);
		if (refusal) {
			// Another window's pane doesn't know this start was refused.
			const here = mountedDockviewEntries().some(
				([mounted]) => mounted === existing.desktopId,
			);
			if (!here) throw new Error(serverSignInNeeded(refusal));
			leaveStartRefusalOnPane(existing, refusal);
		}
		return resumed;
	}
	const panelId = openAgentPanel(desktopId, resumed);
	if (!panelId) {
		throw new Error("managed conversation target desktop is not mounted");
	}
	if (refusal) leaveStartRefusalOnPane({ desktopId, panelId }, refusal);
	return resumed;
}

/** Open an exact provider-native conversation whose local folder has not yet
 * been registered in Dure. The click is the user's explicit path selection:
 * create/reuse only that Project, register one managed Hmux Agent, then mount
 * the pane on the current desktop. No import desktop or seed Agent is created. */
export async function launchDiscoveredLocalConversationPane(input: {
	provider: Provider;
	conversationId: string;
	cwd: string;
	workspaceRoot: string;
	desktopId: string;
	existingOwner?: "reject" | "return";
	position?: PanelPosition;
}): Promise<Agent> {
	const conversationId = input.conversationId.trim();
	const cwd = normalizeSlashPath(input.cwd.trim());
	const workspaceRoot = normalizeSlashPath(input.workspaceRoot.trim());
	const desktopId = input.desktopId.trim();
	if (!isDureProviderConversationRefV1(conversationId)) {
		throw new Error("invalid_conversation_identity");
	}
	if (!providerSupportsExplicitResume(input.provider)) {
		throw new ProviderExplicitResumeUnsupportedError(input.provider);
	}
	if (!input.cwd.trim() || !input.workspaceRoot.trim()) {
		throw new Error("discovered conversation workspace is required");
	}
	if (!desktopId)
		throw new Error("managed conversation target desktop is required");

	const ownership = await resolveManagedConversationOwnership({
		providerId: input.provider,
		conversationId,
		// Its folder is on this computer.
		backendProfileId: LOCAL_BACKEND_PROFILE,
	});
	// A Chat is shown where it is, also one Work listed without a project.
	if (
		ownership.state === "pending" ||
		(ownership.state === "active" &&
			ownership.agent.interactionProfile?.kind !== "structured_protocol")
	) {
		assertConversationOwnerLocation(ownership.agent, { cwd, workspaceRoot });
	}
	if (ownership.state === "active") {
		if (input.existingOwner === "return") return ownership.agent;
		throw new ManagedConversationAlreadyActiveError(ownership.agent.id);
	}

	if (ownership.state === "pending") {
		return launchPreparedManagedConversationPane(ownership.agent, desktopId, {
			ownership,
			...(input.position ? { position: input.position } : {}),
		});
	}

	const before = useStore.getState();
	const project = await before.ensureProjectForPath(workspaceRoot);
	if (project.kind !== "local") {
		throw new Error("discovered local conversation requires a local project");
	}
	const state = useStore.getState();
	const credential = resolveAgentLaunchCredential({
		provider: input.provider,
		activeAccountId: state.activeAccounts[input.provider],
		accounts: state.accounts,
	});
	const id = `agent-${nanoid(8)}`;
	const registration = buildInitialAgentRegistration({
		id,
		name: nextConversationName(state.agents, project.id, input.provider),
		provider: input.provider,
		project,
		worktreePath: cwd,
		branch: "",
		credential,
	});
	const agent: Agent = {
		...registration,
		started: false,
		startedAtMs: Date.now(),
		conversationId,
	};

	return launchPreparedManagedConversationPane(agent, desktopId, {
		existingOwner: input.existingOwner,
		ownership,
		...(input.position ? { position: input.position } : {}),
	});
}

/** Register one exact SSH folder and resume its provider-native conversation.
 * The host/path selection is already confirmed by the caller. Registration is
 * staged before the remote create boundary, while the pane appears only after
 * the remote Host returns and commits its exact generation fence. */
export function launchDiscoveredRemoteConversationPane(input: {
	provider: Provider;
	conversationId: string;
	cwd: string;
	workspaceRoot: string;
	hostId: string;
	desktopId: string;
}): Promise<Agent> {
	const conversationId = input.conversationId.trim();
	const cwd = normalizeSlashPath(input.cwd.trim());
	const workspaceRoot = normalizeSlashPath(input.workspaceRoot.trim());
	const hostId = input.hostId.trim();
	const desktopId = input.desktopId.trim();
	if (!isDureProviderConversationRefV1(conversationId)) {
		return Promise.reject(new Error("invalid_conversation_identity"));
	}
	if (!providerSupportsExplicitResume(input.provider)) {
		return Promise.reject(
			new ProviderExplicitResumeUnsupportedError(input.provider),
		);
	}
	if (!input.cwd.trim() || !input.workspaceRoot.trim()) {
		return Promise.reject(
			new Error("discovered conversation workspace is required"),
		);
	}
	if (!hostId) {
		return Promise.reject(new Error("discovered SSH host is required"));
	}
	if (!desktopId) {
		return Promise.reject(
			new Error("managed conversation target desktop is required"),
		);
	}

	const operationKey = `${hostId}\0${input.provider}\0${conversationId}`;
	const existingOperation = remoteLaunches.get(operationKey);
	if (existingOperation) {
		if (
			existingOperation.cwd !== cwd ||
			existingOperation.workspaceRoot !== workspaceRoot
		) {
			return Promise.reject(projectMoveUnsupported());
		}
		return existingOperation.promise;
	}
	const resumeOwner = (agent: Agent) => {
		assertConversationOwnerLocation(agent, { cwd, workspaceRoot, hostId });
		return resumeRemoteConversationOwner(agent, desktopId);
	};

	const operation = (async () => {
		const initialOwner = exactRemoteConversationOwner(useStore.getState(), {
			provider: input.provider,
			conversationId,
			hostId,
		});
		if (initialOwner) {
			return resumeOwner(initialOwner);
		}

		const project = await useStore
			.getState()
			.ensureProjectForPath(workspaceRoot, hostId);
		if (project.kind !== "ssh" || project.sshHostId !== hostId) {
			throw new Error("discovered remote conversation requires an SSH project");
		}
		const state = useStore.getState();
		const ownerAfterProject = exactRemoteConversationOwner(state, {
			provider: input.provider,
			conversationId,
			hostId,
		});
		if (ownerAfterProject) {
			return resumeOwner(ownerAfterProject);
		}

		const credential = resolveAgentLaunchCredential({
			provider: input.provider,
			activeAccountId: state.activeAccounts[input.provider],
			accounts: state.accounts,
		});
		const id = `agent-${nanoid(8)}`;
		const registration = buildInitialAgentRegistration({
			id,
			name: nextConversationName(state.agents, project.id, input.provider),
			provider: input.provider,
			project,
			worktreePath: cwd,
			branch: "",
			credential,
			...sshAgentLaunchFeatures(project, input.provider, state),
		});
		const agent: Agent = {
			...registration,
			started: false,
			startedAtMs: Date.now(),
			conversationId,
		};
		const rollbackEvidence = launchAgentRegistrationEvidence(agent);
		let racedOwner: Agent | undefined;
		useStore.setState((current) => {
			racedOwner = exactRemoteConversationOwner(current, {
				provider: input.provider,
				conversationId,
				hostId,
			});
			if (racedOwner) return {};
			const currentProject = current.projects.find(
				(candidate) => candidate.id === project.id,
			);
			if (
				currentProject?.kind !== "ssh" ||
				currentProject.sshHostId !== hostId ||
				currentProject.path !== project.path
			) {
				throw new Error(
					"discovered remote project changed before registration",
				);
			}
			return {
				agents: [...current.agents, agent],
				agentActivity: {
					...current.agentActivity,
					[agent.id]: "connecting",
				},
			};
		});
		if (racedOwner) {
			return resumeOwner(racedOwner);
		}

		const admission = await admitManagedCreateRegistration(
			agent,
			(launchAgent) =>
				ensureRemoteManagedAgentRuntime(launchAgent, {
					...REMOTE_BOOTSTRAP_GEOMETRY,
					beforeCreate: () => {
						const current = useStore.getState();
						const registered = current.agents.find((candidate) =>
							sameManagedCreateSource(candidate, launchAgent),
						);
						if (!registered) {
							throw new Error(
								"remote conversation registration changed before create",
							);
						}
						if (
							exactRemoteConversationOwner(
								current,
								{ provider: input.provider, conversationId, hostId },
								launchAgent.id,
							)
						) {
							throw new Error(
								"remote conversation owner appeared before create",
							);
						}
					},
				}),
		);
		if (admission.state === "rejected" && serverSignInNeeded(admission.error)) {
			// Its pane asks how to sign in on the server, and starts it then.
			const panelId = openAgentPanel(desktopId, admission.agent);
			if (panelId) {
				leaveStartRefusalOnPane(
					{ desktopId, panelId },
					admission.error,
				);
				return admission.agent;
			}
		}
		if (admission.state === "rejected") {
			await rollbackCreatedAgentRegistration(admission.agent, rollbackEvidence);
			throw admission.error;
		}
		if (admission.state === "retained") throw admission.error;
		const launched = admission.value.agent;
		if (!openAgentPanel(desktopId, launched)) {
			throw new Error("managed conversation target desktop is not mounted");
		}
		useStore.setState((current) => ({
			stats: {
				...current.stats,
				agentsStarted: current.stats.agentsStarted + 1,
			},
		}));
		return launched;
	})();
	remoteLaunches.set(operationKey, { cwd, workspaceRoot, promise: operation });
	const clearOperation = () => {
		if (remoteLaunches.get(operationKey)?.promise === operation) {
			remoteLaunches.delete(operationKey);
		}
	};
	void operation.then(clearOperation, clearOperation);
	return operation;
}
