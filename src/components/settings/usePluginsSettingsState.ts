import { useMemo } from "react";
import { pluginWorkspaceContext } from "@/lib/plugins/pluginWorkspace";
import { useStore } from "@/store";

/** Store subscriptions for Settings → Agents' Plugins section. */
export function usePluginsSettingsState() {
	const focus = useStore((state) => state.focusCtx);
	const projects = useStore((state) => state.projects);
	return useMemo(() => {
		const workspace = pluginWorkspaceContext(focus, projects);
		return {
			workspaceScopeKey: workspace?.scopeKey ?? null,
			workspaceRoot: workspace?.source === "local" ? workspace.root : null,
		};
	}, [focus, projects]);
}
