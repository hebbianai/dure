// Runs registry commands through the code their shortcuts and menu items
// already use, and reads the app facts that decide which commands apply.

import type {
	AppCommandContext,
	AppCommandRequest,
	PlainAppCommandId,
	SpaceCommandId,
	SshHostCommandId,
	ViewCommandId,
} from "@/lib/commands/appCommands";
import { hasNextUp, goToNextUp } from "@/lib/agents/nextUpNavigation";
import { requestQuickDispatch } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { toggleDesignMode } from "@/lib/design/designModeRuntime";
import { requestPinpointBrowser } from "@/lib/design/pinpointBrowserActivation";
import { openTokenInspectorPanel } from "@/lib/design/tokenInspectorPane";
import { requestFeedback } from "@/lib/feedback/feedbackActivation";
import { openOnboardingPanel } from "@/lib/onboarding/onboardingEntry";
import { resolveLang } from "@/lib/i18n";
import {
	type DurePluginViewContainer,
	pluginLocalizedText,
} from "@/lib/plugins/durePlugins";
import { pluginSidebarContainerKey } from "@/lib/plugins/pluginSidebarSelection";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { DEFAULT_UI_PREFS } from "@/lib/settings/uiPrefs";
import {
	RAIL_VIEWS,
	railView,
	railViewAvailable,
	railViewShownTab,
} from "@/lib/sidebar/railViews";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { sshHostAddressText } from "@/lib/ssh/sshConfigRegistration";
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

/** The app's facts at the moment the palette opens. What only React knows
 * comes in: whether the team space shows, and the plugin views the person
 * can see (usePluginViewsShown). */
export function readAppCommandContext({
	teamSpace,
	pluginViews,
}: {
	readonly teamSpace: boolean;
	readonly pluginViews: readonly DurePluginViewContainer[];
}): AppCommandContext {
	const state = useStore.getState();
	const lang = resolveLang(state.language);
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
		views: [
			...RAIL_VIEWS.filter((view) => railViewAvailable(view, host)).map(
				(view) => ({ key: view.id, name: view.label(), keywords: view.keywords }),
			),
			...pluginViews.map((contribution) => ({
				key: pluginSidebarContainerKey(contribution),
				name: pluginLocalizedText(contribution.container.title, lang),
				keywords: [pluginLocalizedText(contribution.container.title, "en")],
			})),
		],
		shownView: !sidebar.open
			? null
			: sidebar.tab === "plugin"
				? (sidebar.pluginSelection?.containerKey ?? null)
				: railViewShownTab(sidebar.tab, host),
		sshHosts: state.sshHosts.map((sshHost) => ({
			id: sshHost.id,
			name: sshHost.name,
			address: sshHostAddressText(sshHost),
		})),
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

// A view asked for by name opens its panel. The rail stays as the person
// arranged it; "More" carries the chip while the view is off the rail.
const VIEW_RUNNERS: Record<ViewCommandId, (key: string) => void> = {
	"open-view": (key) => {
		const sidebar = useWindowSidebarStore.getState();
		const view = railView(key);
		if (view) sidebar.showTab(view.id);
		else sidebar.openPluginView({ containerKey: key, viewId: null });
	},
};

const SSH_HOST_RUNNERS: Record<SshHostCommandId, (hostId: string) => void> = {
	"open-ssh-terminal": (hostId) => {
		const host = useStore
			.getState()
			.sshHosts.find((candidate) => candidate.id === hostId);
		if (!host) return;
		void openTerminalPanel(revealActiveSpace(), {
			kind: "ssh",
			hostId: host.id,
			hostName: host.name,
		});
	},
};

export function runAppCommand(request: AppCommandRequest): void {
	if ("spaceId" in request) SPACE_RUNNERS[request.command](request.spaceId);
	else if ("view" in request) VIEW_RUNNERS[request.command](request.view);
	else if ("hostId" in request)
		SSH_HOST_RUNNERS[request.command](request.hostId);
	else RUNNERS[request.command]();
}
