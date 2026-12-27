import { useMemo } from "react";
import { HMUX_LOCAL_SHELL_WORKSPACE_ID } from "@/lib/hmux/identity/hmuxProviderSessionSource";
import {
	type HmuxPaneBindingV1,
	isTerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";
import { panelsFromLayout } from "@/lib/workspace/layout/layoutLifecycle";
import { terminalSessionFromPanel } from "@/lib/workspace/layout/terminalSessionRefs";
import { useStore } from "@/store";

export interface SavedLocalTerminal {
	readonly panelId: string;
	readonly sessionId: string;
	readonly binding: HmuxPaneBindingV1;
}

function savedLocalTerminals(layout: unknown): readonly SavedLocalTerminal[] {
	return panelsFromLayout(layout).flatMap((panel) => {
		const session = terminalSessionFromPanel(panel);
		const { binding } = panel.params;
		return session &&
			isTerminalPaneBindingV1(binding) &&
			binding.runtime === "hmux_managed_v1" &&
			binding.source === "local" &&
			binding.workspaceId === HMUX_LOCAL_SHELL_WORKSPACE_ID
			? [{ panelId: panel.id, sessionId: session.sessionId, binding }]
			: [];
	});
}

/** The ordinary terminals on this computer that a Space's saved layout holds.
 * A standalone shell is not one: Dure makes it an ordinary one while its Space
 * is not mounted, which its Host refuses as long as anything is attached
 * (automaticManagedShellService). */
export function useSavedLocalTerminals(
	spaceId: string,
): readonly SavedLocalTerminal[] {
	const layout = useStore((state) => state.layouts[spaceId]);
	return useMemo(() => savedLocalTerminals(layout), [layout]);
}
