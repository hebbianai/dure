import { useMemo } from "react";
import {
	type HmuxPaneBindingV1,
	isHmuxPaneBinding,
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
			isHmuxPaneBinding(binding) &&
			binding.source === "local"
			? [{ panelId: panel.id, sessionId: session.sessionId, binding }]
			: [];
	});
}

/** The free terminals on this computer that a Space's saved layout holds. */
export function useSavedLocalTerminals(
	spaceId: string,
): readonly SavedLocalTerminal[] {
	const layout = useStore((state) => state.layouts[spaceId]);
	return useMemo(() => savedLocalTerminals(layout), [layout]);
}
