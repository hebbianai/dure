// Personal shell target resolution, creation, and explicit retirement for
// desktop Work conversations (#3327).
//
// Each personal shell uses a separate Hmux managed/standalone session in the
// agent's checkout on the agent's computer — never touching, resizing, or
// ending the agent's own session, and never falling back to a local shell for
// a remote server.
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { nanoid } from "nanoid";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import {
	departRemoteHmuxPaneExplicitly,
	hmuxPaneOwnerId,
} from "@/lib/hmux/hmuxPaneRetirement";
import { createRemoteHmuxShellSession } from "@/lib/hmux/remote/remoteHmuxTerminalSession";
import { t } from "@/lib/i18n";
import { hmux } from "@/lib/ipc";
import { asRecord } from "@/lib/payloadGuards";
import { noteSshHostUsed } from "@/lib/ssh/recentSshHost";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import {
	type HmuxManagedPaneBindingV1,
	type HmuxStandalonePaneBindingV1,
	isRemoteHmuxStandalonePaneBinding,
	isTerminalPaneBindingV1,
	type RemoteHmuxStandalonePaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import { createLocalShellSession } from "@/lib/workspace/dock/localTerminal";
import type { Agent, Project, SshHostConfig } from "@/types";

type WorkPersonalTerminalBinding =
	| HmuxManagedPaneBindingV1
	| HmuxStandalonePaneBindingV1
	| RemoteHmuxStandalonePaneBindingV1;

export type WorkPersonalTerminalTarget =
	| {
			readonly source: "local";
			readonly computerName: string;
			readonly cwd: string;
			readonly routeUnavailable?: false;
	  }
	| {
			readonly source: "ssh";
			readonly hostId: string;
			readonly computerName: string;
			readonly cwd: string;
			readonly routeUnavailable?: boolean;
	  };

export interface WorkPersonalTerminalRecord {
	readonly rowKey: string;
	readonly source: "local" | "ssh";
	readonly hostId?: string;
	readonly computerName: string;
	readonly cwd: string;
	readonly ownerId: string;
	readonly sessionId: string;
	readonly workspaceId: string;
	readonly binding: WorkPersonalTerminalBinding;
}

export interface WorkPersonalTerminalDriver {
	createLocal(request: {
		readonly cwd: string;
		readonly sessionId: string;
	}): Promise<{
		readonly sessionId: string;
		readonly workspaceId: string;
		readonly cwd: string;
		readonly binding: HmuxManagedPaneBindingV1 | HmuxStandalonePaneBindingV1;
	}>;
	createRemote(request: {
		readonly hostId: string;
		readonly cwd: string;
		readonly ownerId: string;
	}): Promise<{
		readonly sessionId: string;
		readonly workspaceId: string;
		readonly cwd: string | null;
		readonly binding: RemoteHmuxStandalonePaneBindingV1;
		readonly hostName: string;
	}>;
	endShell(
		record: WorkPersonalTerminalRecord,
		sshHosts: readonly SshHostConfig[],
	): Promise<void>;
}

function currentWindowLabel(): string {
	try {
		return getCurrentWebviewWindow().label;
	} catch {
		return "main";
	}
}

export function createPersonalTerminalOwnerId(): string {
	return hmuxPaneOwnerId(
		currentWindowLabel(),
		"work-personal",
		`work-shell-${nanoid(12)}`,
	);
}

export function reservePersonalTerminalSessionId(): string {
	return `work-shell-${nanoid(10)}`;
}

/** Resolves the computer and checkout folder for a Work conversation's
 * personal shell. Never falls back to `"local"` when a server route is missing
 * or disagrees with the agent's binding. */
export function resolveWorkPersonalTerminalTarget({
	agent,
	project,
	direct,
	sshHosts,
	backendProfileId,
}: {
	readonly agent?: Agent;
	readonly project?: Project;
	readonly direct?: DirectConversation;
	readonly sshHosts: readonly SshHostConfig[];
	readonly backendProfileId?: string;
}): WorkPersonalTerminalTarget | undefined {
	const root = agent?.worktreePath.trim();
	if (!root || !agent || !project || project.id !== agent.projectId) {
		return undefined;
	}
	const agentProfile = agentManagerBackendProfileId(agent);
	if (
		backendProfileId !== undefined &&
		agentProfile !== undefined &&
		backendProfileId !== agentProfile
	) {
		return undefined;
	}
	const profile =
		backendProfileId ??
		agentProfile ??
		(project.kind === "local" ? "local" : undefined);
	if (direct) {
		if (direct.kind !== "dm" || direct.with.length !== 1) return undefined;
		const party = direct.with[0];
		if (
			party.kind !== "agent" ||
			party.agentId !== agent.id ||
			party.here === false
		) {
			return undefined;
		}
		if (profile !== undefined && direct.source.profile !== profile) {
			return undefined;
		}
	}

	const binding = agent.runtimeBinding;
	if (project.kind === "ssh") {
		const hostId = project.sshHostId?.trim() || undefined;
		if (!hostId) return undefined;
		if (binding?.source === "local") return undefined;
		if (binding?.source === "ssh" && binding.hostId !== hostId) {
			return undefined;
		}
		const host = sshHosts.find((candidate) => candidate.id === hostId);
		if (!host) {
			return {
				source: "ssh",
				hostId,
				computerName: hostId,
				cwd: root,
				routeUnavailable: true,
			};
		}
		return {
			source: "ssh",
			hostId: host.id,
			computerName: host.name || host.host,
			cwd: root,
		};
	}

	if (binding?.source === "ssh") return undefined;
	if (profile !== undefined && profile !== "local") return undefined;

	return {
		source: "local",
		computerName: t("common.backend.thisComputer"),
		cwd: root,
	};
}

function isWorkPersonalTerminalBinding(
	value: unknown,
): value is WorkPersonalTerminalBinding {
	if (!isTerminalPaneBindingV1(value)) return false;
	return (
		(value.runtime === "hmux_managed_v1" && value.source === "local") ||
		(value.runtime === "hmux_standalone_v1" && value.source === "local") ||
		isRemoteHmuxStandalonePaneBinding(value)
	);
}

/** Validates a persisted personal shell record so damaged storage never loads
 * a cross-computer or malformed binding. */
export function parseWorkPersonalTerminalRecord(
	rowKey: string,
	value: unknown,
): WorkPersonalTerminalRecord | undefined {
	const raw = asRecord(value);
	if (!raw) return undefined;
	const source = raw.source;
	const computerName = raw.computerName;
	const cwd = raw.cwd;
	const ownerId = raw.ownerId;
	const sessionId = raw.sessionId;
	const workspaceId = raw.workspaceId;
	const binding = raw.binding;
	if (
		(source !== "local" && source !== "ssh") ||
		typeof computerName !== "string" ||
		!computerName.trim() ||
		typeof cwd !== "string" ||
		!cwd.trim() ||
		typeof ownerId !== "string" ||
		!ownerId.trim() ||
		typeof sessionId !== "string" ||
		!sessionId.trim() ||
		typeof workspaceId !== "string" ||
		!workspaceId.trim() ||
		!isWorkPersonalTerminalBinding(binding)
	) {
		return undefined;
	}
	if (binding.sessionId !== sessionId || binding.workspaceId !== workspaceId) {
		return undefined;
	}
	if (source === "ssh") {
		if (
			typeof raw.hostId !== "string" ||
			!raw.hostId.trim() ||
			!isRemoteHmuxStandalonePaneBinding(binding) ||
			binding.hostId !== raw.hostId
		) {
			return undefined;
		}
		return {
			rowKey,
			source: "ssh",
			hostId: raw.hostId,
			computerName,
			cwd,
			ownerId,
			sessionId,
			workspaceId,
			binding,
		};
	}
	if (isRemoteHmuxStandalonePaneBinding(binding)) {
		return undefined;
	}
	return {
		rowKey,
		source: "local",
		computerName,
		cwd,
		ownerId,
		sessionId,
		workspaceId,
		binding,
	};
}

/** Ends only the person's personal shell session through its exact Hmux
 * runtime binding. Never touches an agent's session. */
async function endPersonalShellBinding(
	record: WorkPersonalTerminalRecord,
	sshHosts: readonly SshHostConfig[],
): Promise<void> {
	const { binding } = record;
	if (isRemoteHmuxStandalonePaneBinding(binding)) {
		await departRemoteHmuxPaneExplicitly(
			{ ownerId: record.ownerId, binding },
			sshHosts,
		);
		return;
	}
	if (binding.runtime === "hmux_managed_v1") {
		if (binding.stopFence) {
			await hmux.stopManaged(
				`work-shell-stop-${nanoid(8)}`,
				binding.sessionId,
				binding.workspaceId,
				binding.stopFence,
			);
			return;
		}
		if (binding.createIdempotencyKey) {
			await hmux.stopManagedCreateChain(
				binding.createIdempotencyKey,
				binding.sessionId,
				binding.workspaceId,
			);
			return;
		}
		await hmux.terminateStandalone(binding.sessionId, binding.workspaceId);
		return;
	}
	await hmux.terminateStandalone(binding.sessionId, binding.workspaceId);
}

export const defaultWorkPersonalTerminalDriver: WorkPersonalTerminalDriver = {
	createLocal: async ({ cwd, sessionId }) => {
		const receipt = await createLocalShellSession({ cwd, sessionId });
		return {
			sessionId: receipt.sessionId,
			workspaceId: receipt.workspaceId,
			cwd: receipt.cwd,
			binding: receipt.binding,
		};
	},
	createRemote: async ({ hostId, cwd, ownerId }) => {
		const receipt = await createRemoteHmuxShellSession({
			hostId,
			cwd,
			ownerId,
		});
		noteSshHostUsed(receipt.host.id);
		return {
			sessionId: receipt.session.sessionId,
			workspaceId: receipt.session.workspaceId,
			cwd: receipt.cwd,
			binding: receipt.binding,
			hostName: receipt.host.name || receipt.host.host,
		};
	},
	endShell: endPersonalShellBinding,
};
