// Runs registry commands through the code their shortcuts and menu items
// already use, and reads the app facts that decide which commands apply.

import type {
	AppCommandContext,
	AppCommandRequest,
	PlainAppCommandId,
	SpaceCommandId,
	ViewCommandId,
} from "@/lib/commands/appCommands";
import { hasNextUp, goToNextUp } from "@/lib/agents/nextUpNavigation";
import { requestQuickDispatch } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { toggleDesignMode } from "@/lib/design/designModeRuntime";
import { requestPinpointBrowser } from "@/lib/design/pinpointBrowserActivation";
import { openTokenInspectorPanel } from "@/lib/design/tokenInspectorPane";
import { requestFeedback } from "@/lib/feedback/feedbackActivation";
import { openOnboardingPanel } from "@/lib/onboarding/onboardingEntry";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { DEFAULT_UI_PREFS } from "@/lib/settings/uiPrefs";
import {
	RAIL_VIEWS,
	type RailViewId,
	railViewAvailable,
} from "@/lib/sidebar/railViews";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { DEFAULT_TERMINAL_FONT_SIZE } from "@/lib/terminal/renderer/terminalFont";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { requestNewDesktop } from "@/lib/workspace/desktop/newDesktopActivation";
import { desktopStripTabs } from "@/lib/workspace/desktop/desktopTabOrder";
import { openBrowserPanelOnDesktop } from "@/lib/workspace/dock/openBrowserPanel";
import { openTerminalPanel } from "@/lib/workspace/dock/terminalOpen";
import { openMobileSimulatorPanelOnDesktop } from "@/lib/workspace/dock/openMobileSimulatorPanel";
import { resolveEffectiveInterfaceMode } from "@/lib/workspace/pane/interfaceMode";
import {
	balanceActiveSpacePanes,
	canBalanceActiveSpacePanes,
	canUndoActivePaneMove,
	runPaneShortcutAction,
	toggleActivePaneMaximized,
	undoActivePaneMove,
} from "@/lib/workspace/pane/paneShortcuts";
import { closeActivePane } from "@/lib/workspace/window/windowShortcutHooks";
import { isMainWindow } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";

/** The app's facts at the moment the palette opens. `teamSpace` is whether
 * the team space shows, which only its React provider knows. */
export function readAppCommandContext({
	teamSpace,
}: {
	readonly teamSpace: boolean;
}): AppCommandContext {
	const state = useStore.getState();
	const mode = resolveEffectiveInterfaceMode(state.uiPrefs?.interfaceMode).mode;
	const host = { mode, teamSpace, mainWindow: isMainWindow() };
	const sidebar = useWindowSidebarStore.getState();
	return {
		spaces: desktopStripTabs(
			state.spaces,
			state.uiPrefs?.tabOrder ?? DEFAULT_UI_PREFS.tabOrder,
			state.spaceVisits,
		).map(({ id, name }) => ({ id, name })),
		activeSpaceId: state.activeSpaceId,
		hasActivePane: Boolean(getDockview(state.activeSpaceId)?.activePanel),
		canBalancePanes: canBalanceActiveSpacePanes(),
		canUndoPaneMove: canUndoActivePaneMove(),
		hasNextUp: hasNextUp(),
		devBuild: import.meta.env.DEV,
		proInterface: mode === "pro",
		views: RAIL_VIEWS.filter((view) => railViewAvailable(view, host)).map(
			(view) => view.id,
		),
		shownView: sidebar.open ? sidebar.tab : null,
	};
}

/** The Space a command opens its new pane in: the active one, brought
 * forward from the Work view so the person sees the pane it opened. */
function revealActiveSpace(): string {
	const state = useStore.getState();
	state.setActiveSpace(state.activeSpaceId, "reveal");
	return state.activeSpaceId;
}

function changeTerminalFontSize(size: number | ((current: number) => number)) {
	useStore.getState().setTerminalFontSize(size);
}

/** What ⌘n does with the Space it picked. The Space can have closed while the
 * palette was closing; then there is nothing to switch to. */
function switchToSpace(spaceId: string) {
	const state = useStore.getState();
	if (state.spaces.some((space) => space.id === spaceId)) {
		state.setActiveSpace(spaceId, "reveal");
	}
}

const RUNNERS: Record<PlainAppCommandId, () => void> = {
	"quick-dispatch": () => requestQuickDispatch(),
	"toggle-sidebar": () => useWindowSidebarStore.getState().toggle(),
	"open-settings": () => openSettingsPage(),
	"close-pane": () => closeActivePane(),
	"new-desktop": () => requestNewDesktop(),
	"focus-pane-previous": () => runPaneShortcutAction("focus-pane-previous"),
	"focus-pane-next": () => runPaneShortcutAction("focus-pane-next"),
	"go-to-next-up": () => goToNextUp(),
	"split-right": () => runPaneShortcutAction("split-right"),
	"split-below": () => runPaneShortcutAction("split-below"),
	"balance-panes": () => balanceActiveSpacePanes(),
	"focus-pane-left": () => runPaneShortcutAction("focus-pane-left"),
	"focus-pane-right": () => runPaneShortcutAction("focus-pane-right"),
	"focus-pane-up": () => runPaneShortcutAction("focus-pane-up"),
	"focus-pane-down": () => runPaneShortcutAction("focus-pane-down"),
	"toggle-maximize-pane": () => toggleActivePaneMaximized(),
	"undo-pane-move": () => undoActivePaneMove(),
	"font-inc": () => changeTerminalFontSize((size) => size + 1),
	"font-dec": () => changeTerminalFontSize((size) => size - 1),
	"font-reset": () => changeTerminalFontSize(DEFAULT_TERMINAL_FONT_SIZE),
	"pinpoint-self": () => void toggleDesignMode(),
	"pinpoint-browser": () => requestPinpointBrowser(),
	"send-feedback": () => requestFeedback(),
	"new-terminal": () =>
		void openTerminalPanel(revealActiveSpace(), { kind: "inherited" }),
	"open-browser": () => openBrowserPanelOnDesktop(revealActiveSpace()),
	"open-mobile-simulator": () =>
		openMobileSimulatorPanelOnDesktop(revealActiveSpace()),
	"open-onboarding": () => openOnboardingPanel(revealActiveSpace()),
	"open-token-inspector": () => openTokenInspectorPanel(revealActiveSpace()),
};

const SPACE_RUNNERS: Record<SpaceCommandId, (spaceId: string) => void> = {
	"switch-desktop": switchToSpace,
};

/** A view asked for by name: its panel, open. The rail stays as the person
 * arranged it; "More" carries the chip while the view is off the rail. */
function openView(view: RailViewId) {
	const sidebar = useWindowSidebarStore.getState();
	sidebar.setTab(view);
	if (!sidebar.open) sidebar.toggle();
}

const VIEW_RUNNERS: Record<ViewCommandId, (view: RailViewId) => void> = {
	"open-view": openView,
};

export function runAppCommand(request: AppCommandRequest): void {
	if ("spaceId" in request) SPACE_RUNNERS[request.command](request.spaceId);
	else if ("view" in request) VIEW_RUNNERS[request.command](request.view);
	else RUNNERS[request.command]();
}
