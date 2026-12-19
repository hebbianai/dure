// Quick-dispatch cluster's designated store-wiring point (AGENTS.md fitness
// gate: new src/components/ files read the store only through a cluster
// use* hook, never directly). QuickDispatchOverlay.tsx and
// LazyQuickDispatchOverlay.tsx must not import "@/store" themselves — every
// value they need from global state routes through here.

import { agentSpawnRuntime } from "@/lib/agents/agentSpawnRuntime";
import { useStore } from "@/store";

export function useQuickDispatch() {
	const projects = useStore((s) => s.projects);
	const agents = useStore((s) => s.agents);
	const installedAgents = useStore((s) => s.installedAgents);
	const focusCtx = useStore((s) => s.focusCtx);
	const defaultProvider = useStore((s) => s.uiPrefs.defaultProvider);
	const sshHosts = useStore((s) => s.sshHosts);
	const accounts = useStore((s) => s.accounts);
	const activeAccounts = useStore((s) => s.activeAccounts);
	const quickCommands = useStore((s) => s.uiPrefs.quickCommands);
	const defaultAgentPane = useStore((s) => s.uiPrefs.defaultAgentPane);
	const ensureProjectForPath = useStore((s) => s.ensureProjectForPath);
	return {
		projects,
		agents,
		installedAgents,
		focusCtx,
		defaultProvider,
		accounts,
		activeAccounts,
		sshHosts,
		quickCommands,
		defaultAgentPane,
		ensureProjectForPath,
	};
}

/** What the line about a start needs: whether New agent starts Claude in a
 *  Chat, and how the person calls an SSH host. */
export function useQuickDispatchNoticeContext() {
	const claudeChat = useStore((s) => agentSpawnRuntime("claude", s.uiPrefs) === "chat");
	const sshHosts = useStore((s) => s.sshHosts);
	return {
		claudeChat,
		hostName: (hostId: string | null): string | null => {
			if (hostId === null) return null;
			const host = sshHosts.find(({ id }) => id === hostId);
			return host?.name || host?.host || hostId;
		},
	};
}

/** The desktop to open the full add-agent dialog on when there is no local
 *  project — the same desktopId SpacesPane's own add-agent trigger passes to
 *  WorktreeAgentDialog. */
export function useActiveSpaceId(): string {
	return useStore((s) => s.activeSpaceId);
}
