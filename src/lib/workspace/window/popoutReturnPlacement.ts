/** Minimal Dockview layout shape needed to find which pane holds a popout
 *  window's single Return action and how many panes it returns. */
interface PopoutReturnGridNode {
	readonly type?: string;
	readonly visible?: boolean;
	readonly data?:
		| readonly PopoutReturnGridNode[]
		| {
				readonly views?: readonly string[];
				readonly activeView?: string;
		  };
}

export interface PopoutReturnLayoutApi {
	readonly panels?: readonly { readonly id: string }[];
	readonly groups?: readonly {
		readonly activePanel?: { readonly id: string };
		readonly panels?: readonly { readonly id: string }[];
		readonly api?: {
			readonly isMaximized?: () => boolean;
			readonly isVisible?: boolean;
		};
	}[];
	readonly toJSON?: () => {
		readonly grid?: { readonly root?: PopoutReturnGridNode };
	};
}

function firstVisibleDockedPanelId(
	node: PopoutReturnGridNode | undefined,
): string | undefined {
	if (!node || node.visible === false) return undefined;
	if (node.type === "branch" && Array.isArray(node.data)) {
		for (const child of node.data) {
			const found = firstVisibleDockedPanelId(child);
			if (found) return found;
		}
		return undefined;
	}
	if (node.type === "leaf" && node.data && "views" in node.data) {
		const { views, activeView } = node.data;
		if (!Array.isArray(views) || views.length === 0) return undefined;
		if (activeView && views.includes(activeView)) {
			return activeView;
		}
		return views[0];
	}
	return undefined;
}

/** Panel id of the top-left visible pane (or the maximized pane while one is
 *  maximized) that carries a native-caption popout window's single Return
 *  button. Falls back to the first panel if only floating panes exist. */
export function popoutReturnOwnerPanelId(
	api: PopoutReturnLayoutApi | undefined,
	fallbackPanelId?: string,
): string | undefined {
	if (!api || typeof api.toJSON !== "function") return fallbackPanelId;
	const maximized = api.groups?.find((group) => group.api?.isMaximized?.());
	if (maximized) {
		return maximized.activePanel?.id ?? maximized.panels?.[0]?.id;
	}
	const topLeft = firstVisibleDockedPanelId(api.toJSON()?.grid?.root);
	if (topLeft) return topLeft;
	const visibleGroup = api.groups?.find(
		(group) =>
			group.api?.isVisible !== false &&
			Boolean(group.activePanel?.id ?? group.panels?.[0]?.id),
	);
	if (visibleGroup) {
		return visibleGroup.activePanel?.id ?? visibleGroup.panels?.[0]?.id;
	}
	return api.panels?.[0]?.id;
}

/** Count of panes this pane's Return button will return, or null when another
 *  pane in the popout window owns the window's single Return button. */
export function panePopoutReturnCount(
	api: PopoutReturnLayoutApi | undefined,
	panelId: string,
): number | null {
	if (!api || typeof api.toJSON !== "function") return 1;
	if (popoutReturnOwnerPanelId(api, panelId) !== panelId) return null;
	return Math.max(1, api.panels?.length ?? 1);
}
