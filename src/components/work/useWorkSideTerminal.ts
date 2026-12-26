import { useCallback, useMemo } from "react";
import type { WorkRow } from "@/components/work/useWorkConversations";
import type { HmuxWorkingDirectory } from "@/lib/ipc";
import type { TerminalAttachRecovery } from "@/lib/terminal/terminalAttachRecovery";
import {
	resolveWorkPersonalTerminalTarget,
	type WorkPersonalTerminalRecord,
	type WorkPersonalTerminalTarget,
} from "@/lib/work/workPersonalTerminal";
import { useWorkPersonalTerminalStore } from "@/lib/work/workPersonalTerminalStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";

/** Cluster hook resolving the agent's computer and checkout folder for a
 * personal shell beside a Work conversation (#3327). */
function useWorkPersonalTerminalTarget(
	row: WorkRow | undefined,
): WorkPersonalTerminalTarget | undefined {
	const agent = row?.agent?.app;
	const backendProfileId = row?.agent?.profile;
	const direct = row?.direct;
	const project = useStore((state) =>
		agent
			? state.projects.find((each) => each.id === agent.projectId)
			: undefined,
	);
	const sshHosts = useStore((state) => state.sshHosts);
	return useMemo(
		() =>
			resolveWorkPersonalTerminalTarget({
				agent,
				project,
				direct,
				sshHosts,
				backendProfileId,
			}),
		[agent, project, direct, sshHosts, backendProfileId],
	);
}

/** True when a Work conversation has a remembered or starting personal shell. */
export function useWorkHasPersonalTerminal(rowKey: string | undefined): boolean {
	return useWorkPersonalTerminalStore((state) =>
		rowKey ? state.records.has(rowKey) || state.creating.has(rowKey) : false,
	);
}

/** The personal shell of a Work row: where it runs, and what opens it beside
 * the conversation; absent where the agent has no folder to open one in. */
export function useWorkPersonalShell(row: WorkRow) {
	const target = useWorkPersonalTerminalTarget(row);
	const has = useWorkHasPersonalTerminal(row.key);
	const openTab = useWorkSideStore((state) => state.openTab);
	const { key } = row;
	const open = useMemo(
		() =>
			target || has
				? () => {
						openTab(key, "terminal");
						openWorkPersonalTerminal(key, target);
					}
				: undefined,
		[target, has, openTab, key],
	);
	return { target, open };
}

/** Opens or reattaches the personal shell for `rowKey` in `target`. */
function openWorkPersonalTerminal(
	rowKey: string,
	target: WorkPersonalTerminalTarget | undefined,
): void {
	const store = useWorkPersonalTerminalStore.getState();
	if (store.records.has(rowKey)) return;
	if (!target) return;
	void store.open(rowKey, target);
}

export interface WorkSideTerminalModel {
	readonly record: WorkPersonalTerminalRecord | undefined;
	readonly creating: boolean;
	readonly ending: boolean;
	readonly error: string | undefined;
	readonly computerName: string | undefined;
	readonly source: "local" | "ssh" | undefined;
	readonly cwd: string | undefined;
	readonly routeUnavailable: boolean;
	readonly canOpen: boolean;
	readonly attachRecovery: TerminalAttachRecovery | undefined;
	readonly onOpen: () => void;
	readonly onEnd: () => void;
	readonly onWorkingDirectory: (workingDirectory: HmuxWorkingDirectory) => void;
}

/** State and actions for `WorkSideTerminal` and `WorkSideTerminalActions`.
 * Keeps the original server identity across route changes and connection drops,
 * never opening a local fallback for a server. */
export function useWorkSideTerminal({
	rowKey,
	agentSessionId,
	target,
}: {
	readonly rowKey: string;
	readonly agentSessionId: string;
	readonly target?: WorkPersonalTerminalTarget;
}): WorkSideTerminalModel {
	const record = useWorkPersonalTerminalStore((state) =>
		state.records.get(rowKey),
	);
	const creatingEntry = useWorkPersonalTerminalStore((state) =>
		state.creating.get(rowKey),
	);
	const error = useWorkPersonalTerminalStore((state) =>
		state.errors.get(rowKey),
	);
	const ending = useWorkPersonalTerminalStore((state) =>
		state.ending.has(rowKey),
	);
	const sshHosts = useStore((state) => state.sshHosts);
	const openShell = useWorkPersonalTerminalStore((state) => state.open);
	const endShell = useWorkPersonalTerminalStore((state) => state.end);
	const recoverShell = useWorkPersonalTerminalStore((state) => state.recover);
	const updateWorkingDirectory = useWorkPersonalTerminalStore(
		(state) => state.updateWorkingDirectory,
	);

	// Preserve original computer & folder from the remembered record even when
	// the live route changes or drops.
	const activeSource =
		record?.source ?? creatingEntry?.target.source ?? target?.source;
	const activeComputerName =
		record?.computerName ??
		creatingEntry?.target.computerName ??
		target?.computerName;
	const activeCwd = record?.cwd ?? creatingEntry?.target.cwd ?? target?.cwd;
	const routeUnavailable = useMemo(() => {
		if (record) {
			if (record.source !== "ssh") return false;
			return !sshHosts.some((host) => host.id === record.hostId);
		}
		return Boolean(target?.source === "ssh" && target.routeUnavailable);
	}, [record, sshHosts, target]);

	const onOpen = useCallback(() => {
		if (!target) return;
		void openShell(rowKey, target);
	}, [openShell, rowKey, target]);

	const onEnd = useCallback(() => {
		void endShell(rowKey, {
			guardAgentSessionId: agentSessionId,
			sshHosts,
		});
	}, [endShell, rowKey, agentSessionId, sshHosts]);

	const onWorkingDirectory = useCallback(
		(workingDirectory: HmuxWorkingDirectory) => {
			if (!record) return;
			updateWorkingDirectory(rowKey, record.sessionId, workingDirectory.path);
		},
		[record, rowKey, updateWorkingDirectory],
	);

	const attachRecovery = useMemo<TerminalAttachRecovery | undefined>(() => {
		if (!record) return undefined;
		return {
			ownerKey: `work-personal:${rowKey}:${record.sessionId}`,
			intent: "start_fresh",
			context: `${record.computerName} · ${record.cwd}`,
			resume: () => recoverShell(rowKey, { sshHosts }),
			close: () => {
				void endShell(rowKey, {
					guardAgentSessionId: agentSessionId,
					sshHosts,
				});
			},
		};
	}, [record, rowKey, recoverShell, endShell, agentSessionId, sshHosts]);

	return {
		record,
		creating: creatingEntry !== undefined,
		ending,
		error,
		computerName: activeComputerName,
		source: activeSource,
		cwd: activeCwd,
		routeUnavailable,
		canOpen: Boolean(target && !target.routeUnavailable),
		attachRecovery,
		onOpen,
		onEnd,
		onWorkingDirectory,
	};
}
