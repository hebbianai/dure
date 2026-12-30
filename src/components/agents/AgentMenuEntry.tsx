import { type ReactElement, useLayoutEffect } from "react";
import { create } from "zustand";

type Action = "goal" | "move";

// Dockview mounts a header separately from its panel. Publish only the menu
// entry, so the dialog, draft and busy state stay with their mounted owner.
// Work and the pane can show the same agent at once and have distinct menus.
const useEntries = create<ReadonlyMap<string, ReactElement>>(() => new Map());

export function useAgentMenuEntry(
	menuId: string | undefined,
	action: Action,
	entry: ReactElement | null,
) {
	useLayoutEffect(() => {
		if (!menuId || !entry) return;
		const key = `${action}:${menuId}`;
		useEntries.setState((entries) => new Map(entries).set(key, entry), true);
		return () => {
			const entries = useEntries.getState();
			if (entries.get(key) !== entry) return;
			const next = new Map(entries);
			next.delete(key);
			useEntries.setState(next, true);
		};
	}, [menuId, action, entry]);
}

export function AgentMenuEntry({
	menuId,
	action,
}: {
	menuId: string;
	action: Action;
}) {
	return useEntries((entries) => entries.get(`${action}:${menuId}`)) ?? null;
}
