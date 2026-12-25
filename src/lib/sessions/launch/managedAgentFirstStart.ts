import { agentLoginAccount } from "@/lib/agents/agentAccountChoices";
import {
	isRemoteCredentialUnavailable,
	prepareRemoteAccountLogin,
} from "@/lib/agents/remoteAccountOverlay";
import { t } from "@/lib/i18n";
import { beginManagedRuntimeEnsure } from "@/lib/sessions/launch/managedRuntimeEnsure";
import { MANAGED_BOOTSTRAP_GEOMETRY } from "@/lib/sessions/managed/managedAgentRuntime";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { recoverPanesInTurn } from "@/lib/sessions/managed/recoverPanesInTurn";
import { openAgentPanel } from "@/lib/workspace/dock";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { openTerminal } from "@/lib/workspace/dock/terminalOpen";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** True while the Agent's managed session has no committed create: a binding
 * takes its Host generation from the first create receipt, and one without it
 * names a session its pane can never attach to. The Agent and its worktree
 * were registered, then the start failed (the CLI missing, no credential on
 * the Host) or never ran, or the record predates managed sessions. Starting it
 * is safe either way: a create that did reach the Host is replayed by its
 * idempotent key. (Cleanup asks more of a never-created Agent, in
 * remoteNeverCreatedManagedAgentCleanup, because it deletes.) A local Agent
 * that already has its conversation, and no first command left to run, comes
 * back by the exact Resume, which needs no earlier session. */
export function managedAgentAwaitsFirstStart(agent: Agent): boolean {
	const binding = agent.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1" || binding.stopFence) return false;
	return (
		binding.source === "ssh" ||
		agent.pendingCmd !== undefined ||
		!managedConversationId(agent)
	);
}

/** Starts the Agent's never-created session the way Add Agent's Try again
 * does: the same Agent, create key and worktree, through its binding's own
 * adapter. Only a person's action calls this (Resume, Reconnect, Start fresh,
 * Fork), never a pane mount: a spawn
 * opens its pane before its own create, which carries the first prompt.
 * Resolves true once the create receipt is committed to the Agent's binding,
 * and false at once when there was nothing to start. */
export async function startManagedAgentFirstSession(
	agentId: string,
): Promise<boolean> {
	const agent = useStore
		.getState()
		.agents.find((candidate) => candidate.id === agentId);
	if (!agent || !managedAgentAwaitsFirstStart(agent)) return false;
	// The SSH create forks by the source's ID. A fork made before that was kept
	// has only its command, which the create doesn't read: it would start
	// another conversation in the fork's place (#4018).
	if (
		agent.runtimeBinding?.source === "ssh" &&
		agent.pendingCmd !== undefined &&
		!agent.forkedFromConversationId
	) {
		throw new Error(
			"remote_fork_source_unknown: this fork doesn't say which conversation it starts from; fork again",
		);
	}
	const operation = beginManagedRuntimeEnsure(
		agent,
		MANAGED_BOOTSTRAP_GEOMETRY,
	);
	await operation?.receipt;
	return operation !== undefined;
}

async function openRemoteSignInForAgent(
	desktopId: string,
	agent: Agent,
): Promise<void> {
	const state = useStore.getState();
	const project = state.projects.find((entry) => entry.id === agent.projectId);
	const host = state.sshHosts.find((entry) => entry.id === project?.sshHostId);
	const account = agentLoginAccount(agent, project, state.accounts);
	const dockview = getDockview(desktopId);
	if (!host || !account || !dockview) return;
	const commandLine = await prepareRemoteAccountLogin(
		host,
		agent.worktreePath,
		account,
	);
	await openTerminal(dockview, {
		kind: "ssh",
		hostId: host.id,
		hostName: host.name,
		commandLine,
		title: t("common.loginWithName", { name: account.name }),
	});
}

/** Resume of an Agent from the Spaces list: opens its pane and, when its
 * session was never created, starts it. The pane shows it as being brought
 * back until the start ends. A failed start leaves its cause on the pane's
 * health (shown in the pane body) and opens the Host sign-in when the Host has
 * no credential; the pane's Reconnect starts it again. */
export async function resumeAgentPanel(
	desktopId: string,
	agent: Agent,
): Promise<void> {
	const panelId = openAgentPanel(desktopId, agent);
	if (!panelId || !managedAgentAwaitsFirstStart(agent)) return;
	await recoverPanesInTurn(
		[{ desktopId, panelId }],
		"first_start",
		async (_pane, fail) => {
			try {
				return await startManagedAgentFirstSession(agent.id);
			} catch (error) {
				fail(error instanceof Error ? error.message : String(error));
				if (isRemoteCredentialUnavailable(error)) {
					await openRemoteSignInForAgent(desktopId, agent).catch(() => {});
				}
				return false;
			}
		},
	);
}
