import type { DockviewApi } from "dockview-react";
import { create } from "zustand";
import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { matchesChord, shortcutChord } from "@/lib/settings/shortcutBindings";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { workConversationList } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import {
	getDockview,
	registeredDesktopIdFor,
} from "@/lib/workspace/dock/dockRegistry";
import {
	focusPanelContent,
	navigateToPanel,
} from "@/lib/workspace/dock/panelFocusHandoff";
import { visiblePaneFromLayout } from "@/lib/workspace/pane/paneFocusNavigation";
import {
	type HistoryDirection,
	sameWindowPlace,
	type WindowPlace,
	WindowPlaceHistory,
} from "@/lib/workspace/window/windowPlaceHistory";
import { useStore } from "@/store";

export const useWindowHistory = create(() => ({ back: false, forward: false }));
let history = new WindowPlaceHistory();
let installed = false;
let onlySpace: string | undefined;
let queued = false;
let restoring: WindowPlace | undefined;

function workKeys(): Set<string> {
	const agents = useStore.getState().agents.map((agent) => ({
		id: agent.id,
		profile: agentManagerBackendProfileId(agent) ?? LOCAL_BACKEND_PROFILE,
		managed: false,
		leads: false,
		needsPerson: false,
		session: "unreached" as const,
	}));
	return new Set(
		workConversationList(
			agents,
			directConversations().getState().rows,
		).every.map(({ key }) => key),
	);
}

function shownPlace(): WindowPlace | undefined {
	const state = useStore.getState();
	const tab = onlySpace ? "spaces" : useWindowSidebarStore.getState().tab;
	if (tab === "work") {
		const work = useWorkConversationStore.getState();
		if (useWorkNewStore.getState().open) return { kind: "new" };
		if (work.opening) return undefined; // The requested conversation has not painted yet.
		const keys = workKeys();
		if (work.selected && keys.has(work.selected))
			return { kind: "work", key: work.selected };
		return keys.size === 0 ? { kind: "new" } : undefined;
	}
	if (tab === "channels") return { kind: "channels" };
	const space = onlySpace ?? state.activeSpaceId;
	if (!space) return undefined;
	const api = getDockview(space);
	const pane = api
		? api.activePanel?.id
		: visiblePaneFromLayout(state.layouts[space]);
	return { kind: "space", space, pane, tab };
}

function available(place: WindowPlace): boolean {
	if (place.kind === "work") return workKeys().has(place.key);
	if (place.kind !== "space") return !onlySpace;
	const state = useStore.getState();
	if (
		onlySpace
			? place.space !== onlySpace
			: !state.spaces.some(({ id }) => id === place.space)
	)
		return false;
	if (!place.pane) return true;
	const api = getDockview(place.space);
	if (!api)
		return (
			visiblePaneFromLayout(state.layouts[place.space], place.pane) ===
			place.pane
		);
	const panel = api.getPanel(place.pane);
	return Boolean(
		panel &&
			panel.group.api.location.type === "grid" &&
			panel.group.api.isVisible,
	);
}

function publish(): void {
	const back = history.canMove("back", available);
	const forward = history.canMove("forward", available);
	const previous = useWindowHistory.getState();
	if (back !== previous.back || forward !== previous.forward)
		useWindowHistory.setState({ back, forward });
}

function record(place = shownPlace()): void {
	if (!installed) return;
	if (restoring) {
		if (place && sameWindowPlace(restoring, place)) restoring = undefined;
		else if (available(restoring)) return;
		else restoring = undefined;
	}
	history.visit(place);
	publish();
}

function schedule(): void {
	if (queued) return;
	queued = true;
	queueMicrotask(() => {
		queued = false;
		record();
	});
}

/** The existing focus probe reports actual pane visits. Hidden Spaces must
 * not overwrite the Work place on screen or enter this window's history. */
export function recordPaneFocus(
	api: DockviewApi,
	pane: string | undefined,
): void {
	const place = shownPlace();
	if (place?.kind === "space" && place.space === registeredDesktopIdFor(api))
		record({ ...place, pane });
	else if (installed) publish();
}

/** Restore presentation only: no post, launch, reopening of a closed pane,
 * or foregrounding of another window. */
export function navigateWindowHistory(direction: HistoryDirection): boolean {
	record();
	const target = history.move(direction, available);
	if (!target) {
		publish();
		return false;
	}
	restoring = target;
	if (target.kind === "new" || target.kind === "work") {
		if (target.kind === "new") useWorkConversationStore.getState().leaveAppRequests();
		useWorkNewStore.setState({ open: target.kind === "new" });
		if (target.kind === "work")
			useWorkConversationStore.getState().select(target.key);
		useWindowSidebarStore.getState().setTab("work");
	} else if (target.kind === "channels") {
		useWindowSidebarStore.getState().setTab("channels");
	} else {
		if (onlySpace) {
			const api = getDockview(target.space);
			if (api && target.pane) focusPanelContent(api, target.pane);
		} else {
			if (target.pane) navigateToPanel(target.space, target.pane);
			else useStore.getState().setActiveSpace(target.space, "reveal");
			useWindowSidebarStore.getState().setTab(target.tab);
		}
	}
	record();
	publish();
	return true;
}

/** Installed once with the window's shortcuts; each WebView owns its cursor. */
export function installWindowPlaceHistory(targetSpace?: string): () => void {
	history = new WindowPlaceHistory();
	onlySpace = targetSpace;
	installed = true;
	restoring = undefined;
	record();
	const stops = [
		useWorkConversationStore.subscribe(schedule),
		useWorkNewStore.subscribe(schedule),
		useWindowSidebarStore.subscribe(schedule),
		directConversations().subscribe(schedule),
		useStore.subscribe((state, before) => {
			if (
				state.activeSpaceId !== before.activeSpaceId ||
				state.spaces !== before.spaces ||
				state.agents !== before.agents ||
				state.layouts !== before.layouts
			)
				schedule();
		}),
	];
	// A different user action can supersede a cold-Space handoff. History
	// controls keep the cursor while that handoff is still mounting.
	const pointer = (event: PointerEvent) => {
		if (
			event.button > 2 ||
			(event.target instanceof Element &&
				event.target.closest("[data-window-history]"))
		)
			return;
		restoring = undefined;
	};
	const keyboard = (event: KeyboardEvent) => {
		const overrides = useStore.getState().shortcutOverrides;
		if (
			(["focus-pane-previous", "focus-pane-next"] as const).some((id) =>
				matchesChord(shortcutChord(id, overrides), event),
			)
		)
			return;
		restoring = undefined;
	};
	const mouse = (event: MouseEvent) => {
		if (event.button !== 3 && event.button !== 4) return;
		event.preventDefault();
		event.stopPropagation();
		if (event.type === "mouseup")
			navigateWindowHistory(event.button === 3 ? "back" : "forward");
	};
	window.addEventListener("pointerdown", pointer, true);
	window.addEventListener("keydown", keyboard, true);
	for (const event of ["mousedown", "mouseup", "auxclick"] as const)
		window.addEventListener(event, mouse, true);
	return () => {
		installed = false;
		for (const stop of stops) stop();
		window.removeEventListener("pointerdown", pointer, true);
		window.removeEventListener("keydown", keyboard, true);
		for (const event of ["mousedown", "mouseup", "auxclick"] as const)
			window.removeEventListener(event, mouse, true);
	};
}
