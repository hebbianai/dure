import { emitTo } from "@tauri-apps/api/event";
import {
	getAllWebviewWindows,
	getCurrentWebviewWindow,
} from "@tauri-apps/api/webviewWindow";
import { isRecord } from "@/lib/payloadGuards";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import { requestDesktopPrewarm } from "@/lib/workspace/desktop/desktopPrewarm";
import { isDesktopWorkspaceWindowLabel } from "@/lib/workspace/desktop/desktopVisibilityLease";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { useStore } from "@/store";
import {
	MOUNTED_WINDOW_REQUEST_EVENT,
	MOUNTED_WINDOW_RESPONSE_EVENT,
	type MountedWorkspaceWindow,
	mountedWindowGeneration,
	mountedWindowIdentifier,
	parseMountedWorkspaceWindow,
} from "./mountedWindowIdentity";
import { presentingWindowLabel } from "./windowLabel";
import {
	collectWindowSamples,
	type WindowSampleRequest,
} from "./windowSampleCollection";

export interface WorkspaceWindowObservation {
	desktopId: string;
	windowLabel: string;
	active: boolean;
	mount: MountedWorkspaceWindow | null;
}
interface WorkspaceWindowRequest extends WindowSampleRequest {
	desktopId: string;
}
export interface WorkspaceWindowCollector {
	currentWindowLabel(): string;
	listWindowLabels(): Promise<string[]>;
	readLocal(desktopId: string): WorkspaceWindowObservation;
	listenResponse(listener: (payload: unknown) => void): Promise<() => void>;
	emitRequest(
		windowLabel: string,
		request: WorkspaceWindowRequest,
	): Promise<void>;
}

export function observeMountedWorkspaceWindow(
	desktopId: string,
): WorkspaceWindowObservation {
	const state = useStore.getState();
	const api = getDockview(desktopId);
	const windowLabel = getCurrentWebviewWindow().label;
	return {
		desktopId,
		windowLabel,
		active: state.activeSpaceId === desktopId,
		mount:
			api && state.spaces.some((space) => space.id === desktopId)
				? {
						schemaVersion: 1,
						desktopId,
						dockviewId: api.id,
						windowLabel,
						windowGeneration: mountedWindowGeneration,
					}
				: null,
	};
}

const collector: WorkspaceWindowCollector = {
	currentWindowLabel: () => getCurrentWebviewWindow().label,
	listWindowLabels: async () =>
		(await getAllWebviewWindows()).map((window) => window.label),
	readLocal: observeMountedWorkspaceWindow,
	listenResponse: (listener) =>
		listenWhenReady<unknown>(
			MOUNTED_WINDOW_RESPONSE_EVENT,
			(event) => listener(event.payload),
			{
				target: {
					kind: "WebviewWindow",
					label: getCurrentWebviewWindow().label,
				},
			},
		),
	emitRequest: (windowLabel, request) =>
		emitTo(
			{ kind: "WebviewWindow", label: windowLabel },
			MOUNTED_WINDOW_REQUEST_EVENT,
			request,
		),
};

export async function resolveMountedWorkspaceWindow(
	desktopId: string,
	selectedWindowLabel?: string,
	transport: WorkspaceWindowCollector = collector,
	timeoutMs = 500,
): Promise<MountedWorkspaceWindow> {
	if (
		!mountedWindowIdentifier(desktopId) ||
		(selectedWindowLabel !== undefined &&
			!isDesktopWorkspaceWindowLabel(selectedWindowLabel))
	) {
		throw new PaneCommandError(
			"invalid_request",
			"The destination workspace is invalid.",
		);
	}
	const { samples, expectedWindowLabels } = await collectWindowSamples(
		{
			currentWindowLabel: transport.currentWindowLabel,
			listWindowLabels: async () =>
				(await transport.listWindowLabels()).filter(
					(label) =>
						isDesktopWorkspaceWindowLabel(label) &&
						(selectedWindowLabel === undefined ||
							label === selectedWindowLabel),
				),
			readLocal: () => transport.readLocal(desktopId),
			listenResponse: transport.listenResponse,
			emitRequest: transport.emitRequest,
		},
		(value) => {
			if (
				!isRecord(value) ||
				!mountedWindowIdentifier(value.requestId) ||
				!isRecord(value.sample)
			)
				return undefined;
			const sample = value.sample;
			if (
				sample.desktopId !== desktopId ||
				!mountedWindowIdentifier(sample.windowLabel) ||
				typeof sample.active !== "boolean"
			)
				return undefined;
			const mount =
				sample.mount === null
					? null
					: parseMountedWorkspaceWindow(sample.mount);
			if (
				mount === undefined ||
				(mount &&
					(mount.desktopId !== desktopId ||
						mount.windowLabel !== sample.windowLabel))
			)
				return undefined;
			return {
				requestId: value.requestId,
				sample: {
					desktopId,
					windowLabel: sample.windowLabel,
					active: sample.active,
					mount,
				},
			};
		},
		timeoutMs,
		(requestId, replyWindowLabel) => ({
			requestId,
			replyWindowLabel,
			desktopId,
		}),
	);
	if (expectedWindowLabels.some((label) => !samples.has(label)))
		throw new PaneCommandError(
			"pane_not_found",
			"A destination window has not reported its mounted workspace.",
		);
	const mounts = [...samples.values()].filter(
		(sample) =>
			sample.mount &&
			(selectedWindowLabel === undefined ||
				sample.windowLabel === selectedWindowLabel),
	);
	const active = mounts.filter((sample) => sample.active);
	const candidates = active.length ? active : mounts;
	if (candidates.length !== 1)
		throw new PaneCommandError(
			candidates.length ? "pane_ambiguous" : "pane_not_found",
			"The destination workspace has no unique mounted window.",
		);
	return candidates[0].mount!;
}

/** How long a pane move lets the windows take: a window it has just opened to
 * show its Space, and every window to answer. A window that is still loading
 * its page hears a question only once it listens, and a move asks every window
 * where a Space and a pane are shown. With half a second, a move made while
 * another window loaded failed, and a "Return" then left its pane in a Space
 * no window shows (#3635). */
export const LOADING_WINDOW_WAIT_MS = 30_000;

/** What is left of a limit for the windows. A question gets half a second at
 * the least. */
export function windowWaitLeft(deadline: number) {
	return Math.max(500, deadline - Date.now());
}

/** Await observable frontend readiness before any transfer mutation. Repeated
 * samples are reads; an unanswered/new native window never authorizes a move.
 * `waitMs` is how long the caller lets an open window take; the wait ends at
 * once when the window is gone. */
export async function waitForMountedWorkspaceWindow(
	desktopId: string,
	windowLabel: string,
	waitMs = 5_000,
	transport: WorkspaceWindowCollector = collector,
): Promise<MountedWorkspaceWindow> {
	const deadline = Date.now() + waitMs;
	for (;;) {
		try {
			return await resolveMountedWorkspaceWindow(
				desktopId,
				windowLabel,
				transport,
				Math.min(500, Math.max(1, deadline - Date.now())),
			);
		} catch (error) {
			if (
				!(error instanceof PaneCommandError) ||
				error.code !== "pane_not_found" ||
				Date.now() >= deadline ||
				// A window closed while it loaded will not report.
				!(await transport.listWindowLabels()).includes(windowLabel)
			)
				throw error;
		}
		await new Promise<void>((resolve) =>
			setTimeout(resolve, Math.min(100, Math.max(0, deadline - Date.now()))),
		);
	}
}

export function revalidateMountedWorkspaceWindow(
	owner: MountedWorkspaceWindow,
): void {
	const current = observeMountedWorkspaceWindow(owner.desktopId).mount;
	if (
		!current ||
		current.windowLabel !== owner.windowLabel ||
		current.windowGeneration !== owner.windowGeneration ||
		current.dockviewId !== owner.dockviewId
	) {
		throw new PaneCommandError(
			"pane_changed",
			"The destination workspace owner changed.",
		);
	}
}

/** A cold normal Space uses WorkspaceDeck's existing admission policy. Read
 * every window again afterward; prewarming never resolves a missing peer.
 * `waitMs` is how long the caller lets the windows take to answer, over both
 * reads; warming a cold Space has its own five seconds between them. */
export async function resolveReadyWorkspaceWindow(
	desktopId: string,
	waitMs: number,
): Promise<MountedWorkspaceWindow> {
	const deadline = Date.now() + waitMs;
	try {
		return await resolveMountedWorkspaceWindow(
			desktopId,
			undefined,
			undefined,
			waitMs,
		);
	} catch (error) {
		if (!(error instanceof PaneCommandError) || error.code !== "pane_not_found")
			throw error;
		const space = useStore
			.getState()
			.spaces.find((candidate) => candidate.id === desktopId);
		if (!space || space.kind === "popout") throw error;
		const current = getCurrentWebviewWindow().label;
		const label = presentingWindowLabel(space, current);
		if (label === current) requestDesktopPrewarm(desktopId);
		else
			await emitTo(
				{ kind: "WebviewWindow", label },
				MOUNTED_WINDOW_REQUEST_EVENT,
				{
					requestId: crypto.randomUUID(),
					replyWindowLabel: current,
					desktopId,
					prepareWorkspace: true,
				},
			);
		await waitForMountedWorkspaceWindow(desktopId, label);
		return resolveMountedWorkspaceWindow(
			desktopId,
			undefined,
			undefined,
			windowWaitLeft(deadline),
		);
	}
}
