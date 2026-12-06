import type { IDockviewPanelHeaderProps } from "dockview-react";
import { Maximize2, Minimize2 } from "lucide-react";
import type { ReactNode } from "react";
import { PaneActionButton } from "@/components/workspace/PaneActionButton";
import { useDockviewPaneMaximized } from "@/components/workspace/useDockviewPaneMaximized";
import { t } from "@/lib/i18n";
import { toggleMaximizedPane } from "@/lib/workspace/pane/paneMaximize";

export interface PaneMaximizeToggle {
	readonly maximized: boolean;
	readonly label: string;
	readonly icon: ReactNode;
	toggle(): void;
}

/** The pane's Maximize / Restore toggle (#392), for the header button and the
 * ⋮ menu that carries it once a narrow header folds the button away.
 * Maximized, the pane covers the window's layout area; the rest returns
 * unchanged on restore. Grid panes only — a floating pane already sits above
 * the layout, so it has none. The same toggle is a rebindable shortcut, and
 * Esc also restores (paneShortcuts.ts). */
export function usePaneMaximizeToggle({
	api,
	containerApi,
}: Pick<IDockviewPanelHeaderProps, "api" | "containerApi">):
	| PaneMaximizeToggle
	| undefined {
	const state = useDockviewPaneMaximized(api, containerApi);
	if (!state) return undefined;
	const maximized = state === "maximized";
	return {
		maximized,
		label: maximized
			? t("workspace.pane.restore")
			: t("workspace.pane.maximize"),
		icon: maximized ? <Minimize2 /> : <Maximize2 />,
		toggle: () =>
			toggleMaximizedPane(containerApi, containerApi.getPanel(api.id)),
	};
}

export function PaneMaximizeButton({
	toggle,
}: {
	toggle: PaneMaximizeToggle | undefined;
}) {
	if (!toggle) return null;
	return (
		<PaneActionButton
			label={toggle.label}
			onClick={toggle.toggle}
			active={toggle.maximized}
		>
			{toggle.icon}
		</PaneActionButton>
	);
}
