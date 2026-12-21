// Quick-dispatch cluster's designated store-wiring point (AGENTS.md fitness
// gate: new src/components/ files read the store only through a cluster
// use* hook, never directly). QuickDispatchOverlay.tsx and
// LazyQuickDispatchOverlay.tsx must not import "@/store" themselves — every
// value they need from global state routes through here.

import { agentSpawnRuntime } from "@/lib/agents/agentSpawnRuntime";
import { useStore } from "@/store";

/** What the line about a start needs: whether New agent starts Claude in a
 *  Chat, and how the person calls an SSH host. */
export function useQuickDispatchNoticeContext() {
	const claudeChat = useStore((s) => agentSpawnRuntime("claude", s.uiPrefs) === "chat");
	const sshHosts = useStore((s) => s.sshHosts);
	return {
		claudeChat,
		hostName: (host: { id: string; address: string } | null): string | null =>
			host && (sshHosts.find(({ id }) => id === host.id)?.name || host.address),
	};
}
