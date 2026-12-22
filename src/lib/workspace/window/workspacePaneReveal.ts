import { emitTo } from "@tauri-apps/api/event";
import {
	getCurrentWebviewWindow,
	WebviewWindow,
} from "@tauri-apps/api/webviewWindow";
import { boundedNonEmptyString, isRecord } from "@/lib/payloadGuards";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import { navigateToPanel } from "@/lib/workspace/dock/panelFocusHandoff";
import { resolveMountedWorkspaceWindow } from "@/lib/workspace/window/mountedWorkspaceWindow";
import {
	lookupSecondaryWindow,
	revealSecondaryWindow,
} from "@/lib/workspace/window/secondaryWindowOperation";
import {
	isFullDesktopWindowLabel,
	MAIN_WINDOW_LABEL,
	popoutWindowLabel,
	spaceWindowAccepts,
} from "@/lib/workspace/window/windowLabel";
import { useStore } from "@/store";
import type { Space } from "@/types";

const WORKSPACE_PANE_REVEAL_EVENT = "dure://workspace/reveal-pane";
const MAX_REVEAL_ID_CHARS = 256;

interface WorkspacePaneRevealPayload {
	readonly desktopId: string;
	readonly panelId: string;
}

export interface WorkspacePaneRevealWindow {
	readonly label: string;
	show(): Promise<void>;
	unminimize(): Promise<void>;
	setFocus(): Promise<void>;
}

export interface WorkspacePaneRevealTransport {
	currentWindowLabel(): string;
	getSpaces(): readonly Pick<Space, "id" | "kind">[];
	navigateLocally(desktopId: string, panelId: string): void;
	resolveMountedWindowLabel(desktopId: string): Promise<string | undefined>;
	getWindowByLabel(label: string): Promise<WorkspacePaneRevealWindow | null>;
	getAllWindows(): Promise<readonly WorkspacePaneRevealWindow[]>;
	emitReveal(
		targetWindowLabel: string,
		payload: WorkspacePaneRevealPayload,
	): Promise<void>;
	bringWindowForward(window: WorkspacePaneRevealWindow): Promise<void>;
}

const defaultTransport: WorkspacePaneRevealTransport = {
	currentWindowLabel: () => getCurrentWebviewWindow().label,
	getSpaces: () => useStore.getState().spaces,
	navigateLocally: navigateToPanel,
	resolveMountedWindowLabel: async (desktopId) => {
		try {
			return (await resolveMountedWorkspaceWindow(desktopId)).windowLabel;
		} catch {
			return undefined;
		}
	},
	getWindowByLabel: (label) =>
		lookupSecondaryWindow(() => WebviewWindow.getByLabel(label)),
	getAllWindows: () => WebviewWindow.getAll(),
	emitReveal: (targetWindowLabel, payload) =>
		emitTo(
			{ kind: "WebviewWindow", label: targetWindowLabel },
			WORKSPACE_PANE_REVEAL_EVENT,
			payload,
		),
	bringWindowForward: (win) => revealSecondaryWindow(win),
};

function parseRevealPayload(
	value: unknown,
): WorkspacePaneRevealPayload | undefined {
	if (!isRecord(value)) return undefined;
	if (
		!boundedNonEmptyString(value.desktopId, MAX_REVEAL_ID_CHARS) ||
		!boundedNonEmptyString(value.panelId, MAX_REVEAL_ID_CHARS)
	) {
		return undefined;
	}
	return { desktopId: value.desktopId, panelId: value.panelId };
}

/** Whether `label` can present panes of `desktopId` in its own WebView. */
function windowCanPresentSpace(
	desktopId: string,
	spaces: readonly Pick<Space, "id" | "kind">[],
	label: string,
): boolean {
	const space = spaces.find((candidate) => candidate.id === desktopId);
	return space !== undefined && spaceWindowAccepts(space, label);
}

async function findTargetWindow(
	space: Pick<Space, "id" | "kind">,
	transport: WorkspacePaneRevealTransport,
): Promise<WorkspacePaneRevealWindow | null> {
	const mountedLabel = await transport.resolveMountedWindowLabel(space.id);
	if (mountedLabel && spaceWindowAccepts(space, mountedLabel)) {
		const mounted = await transport.getWindowByLabel(mountedLabel);
		if (mounted) return mounted;
	}
	if (space.kind === "popout") {
		return transport.getWindowByLabel(popoutWindowLabel(space.id));
	}
	const main = await transport.getWindowByLabel(MAIN_WINDOW_LABEL);
	if (main) return main;
	const all = await transport.getAllWindows();
	return (
		all.find((candidate) => isFullDesktopWindowLabel(candidate.label)) ?? null
	);
}

/** Reveals an existing pane in whichever WebView owns its Space, bringing that
 * window forward when it is another window. Returns false when no open window
 * can present the target Space so callers never misreport success. */
export async function revealPaneInOwningWindow(
	desktopId: string,
	panelId: string,
	transport: WorkspacePaneRevealTransport = defaultTransport,
): Promise<boolean> {
	const spaces = transport.getSpaces();
	const space = spaces.find((candidate) => candidate.id === desktopId);
	if (!space) return false;
	const currentLabel = transport.currentWindowLabel();
	if (spaceWindowAccepts(space, currentLabel)) {
		transport.navigateLocally(desktopId, panelId);
		return true;
	}
	const targetWindow = await findTargetWindow(space, transport);
	if (!targetWindow) return false;
	await transport.emitReveal(targetWindow.label, { desktopId, panelId });
	await transport.bringWindowForward(targetWindow);
	return true;
}

/** Handles pane-reveal requests sent from another WebView (such as a popout
 * window revealing a live session that lives in a normal Space). */
export function subscribeWorkspacePaneReveal(): () => void {
	const currentLabel = getCurrentWebviewWindow().label;
	const listening = listenWhenReady<unknown>(
		WORKSPACE_PANE_REVEAL_EVENT,
		(event) => {
			const payload = parseRevealPayload(event.payload);
			if (!payload) return;
			if (
				!windowCanPresentSpace(
					payload.desktopId,
					useStore.getState().spaces,
					currentLabel,
				)
			) {
				return;
			}
			navigateToPanel(payload.desktopId, payload.panelId);
		},
		{ target: { kind: "WebviewWindow", label: currentLabel } },
	).catch((error) => {
		console.warn("[window-sync] workspace pane reveal subscription failed", error);
		return () => {};
	});
	return () => {
		void listening.then((stop) => stop());
	};
}
