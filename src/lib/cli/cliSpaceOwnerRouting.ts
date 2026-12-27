import type { UnlistenFn } from "@tauri-apps/api/event";
import { emitTo } from "@tauri-apps/api/event";
import {
	getAllWebviewWindows,
	getCurrentWebviewWindow,
} from "@tauri-apps/api/webviewWindow";
import { resolveCliSpaceId } from "@/lib/cli/cliSpaceIdentity";
import type { CliRequest } from "@/lib/hmux/remote/remoteHmuxShellCliRequest";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import { isDesktopWorkspaceWindowLabel } from "@/lib/workspace/desktop/desktopVisibilityLease";
import {
	getDockview,
	waitForDesktopDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { spaceWindowOpeningError } from "@/lib/workspace/pane/paneCommandError";
import {
	MAIN_WINDOW_LABEL,
	spaceWindowAccepts,
	spaceWindowLabel,
} from "@/lib/workspace/window/windowLabel";
import {
	collectWindowSamples,
	type WindowSampleRequest,
	type WindowSampleResponse,
} from "@/lib/workspace/window/windowSampleCollection";
import { openPopoutWindowQuietly } from "@/lib/workspace/window/windows";
import { useStore } from "@/store";
import type { Space } from "@/types";

const SPACE_OWNER_REQUEST_EVENT = "dure://cli/space-owner/request";
const SPACE_OWNER_RESPONSE_EVENT = "dure://cli/space-owner/response";
const SPACE_OWNER_COLLECTION_TIMEOUT_MS = 500;
/** How long a Space's own window may take to show it before a request for
 * that Space is answered without it. The app gives a request five seconds to
 * be claimed (`REQUEST_TIMEOUT` in src-tauri/src/server.rs), and the windows
 * are asked who shows the Space before that. A move waits as long for the
 * window of the Space its pane went to, although it is claimed by then: one
 * limit for a window that opens for a request. */
const OWN_WINDOW_WAIT_MS = 3_000;
/** Requests that run only where their Space is shown. A pane is closed, or
 * moved away, from the Space's saved layout as well, so those open no window
 * for it. A move shows the Space the pane went to once it is made
 * (cliDesktopPaneLifecycle.ts). */
const RUNS_ONLY_WHERE_SHOWN: ReadonlySet<string> = new Set([
	"hmux.create",
	"pane.open",
	"space.activate",
	"desktop.activate",
]);

interface SpaceOwnerRequest extends WindowSampleRequest {
	spaceId: string;
}

export interface SpaceOwnerObservation {
	spaceId: string;
	windowLabel: string;
	mounted: boolean;
	active: boolean;
}

/** `elsewhere`: another window runs the request: this one forwarded it
 * there, it was addressed there, or it is left to the main window, which
 * opens the Space's own window. The window that runs it claims and completes
 * it. */
export type CliSpaceOwnerRoute =
	| { kind: "local"; spaceId?: string }
	| { kind: "elsewhere" };

type SpaceWindowIdentity = Pick<Space, "id" | "kind">;

function record(value: unknown): value is Record<string, unknown> {
	return value !== null && typeof value === "object" && !Array.isArray(value);
}

function parseOwnerRequest(value: unknown): SpaceOwnerRequest | undefined {
	if (!record(value)) return undefined;
	const { requestId, spaceId, replyWindowLabel } = value;
	return typeof requestId === "string" &&
		typeof spaceId === "string" &&
		typeof replyWindowLabel === "string"
		? { requestId, spaceId, replyWindowLabel }
		: undefined;
}

function parseOwnerObservation(
	value: unknown,
): SpaceOwnerObservation | undefined {
	if (!record(value)) return undefined;
	const { spaceId, windowLabel, mounted, active } = value;
	return typeof spaceId === "string" &&
		typeof windowLabel === "string" &&
		typeof mounted === "boolean" &&
		typeof active === "boolean"
		? { spaceId, windowLabel, mounted, active }
		: undefined;
}

function parseOwnerResponse(
	value: unknown,
): WindowSampleResponse<SpaceOwnerObservation> | undefined {
	if (!record(value) || typeof value.requestId !== "string") return undefined;
	const sample = parseOwnerObservation(value.sample);
	return sample ? { requestId: value.requestId, sample } : undefined;
}

function localObservation(spaceId: string): SpaceOwnerObservation {
	const state = useStore.getState();
	return {
		spaceId,
		windowLabel: getCurrentWebviewWindow().label,
		mounted:
			state.spaces.some((space) => space.id === spaceId) &&
			getDockview(spaceId) !== undefined,
		active: state.activeSpaceId === spaceId,
	};
}

export interface SpaceOwnerCollector {
	currentWindowLabel(): string;
	listWindowLabels(): Promise<string[]>;
	readLocal(spaceId: string): SpaceOwnerObservation;
	readSpace(spaceId: string): SpaceWindowIdentity | undefined;
	listenResponse(listener: (payload: unknown) => void): Promise<UnlistenFn>;
	emitRequest(windowLabel: string, request: SpaceOwnerRequest): Promise<void>;
}

const collector: SpaceOwnerCollector = {
	currentWindowLabel: () => getCurrentWebviewWindow().label,
	listWindowLabels: async () =>
		(await getAllWebviewWindows()).map((window) => window.label),
	readLocal: localObservation,
	readSpace: (spaceId) =>
		useStore.getState().spaces.find((space) => space.id === spaceId),
	listenResponse: (listener) =>
		listenWhenReady<unknown>(SPACE_OWNER_RESPONSE_EVENT, (event) =>
			listener(event.payload),
		),
	emitRequest: (windowLabel, request) =>
		emitTo(
			{ kind: "WebviewWindow", label: windowLabel },
			SPACE_OWNER_REQUEST_EVENT,
			request,
		),
};

/** A Space ID that cannot form a window label has no window to present it. */
function hostsSpace(space: SpaceWindowIdentity, windowLabel: string) {
	try {
		return spaceWindowAccepts(space, windowLabel);
	} catch {
		return false;
	}
}

function homeWindowLabel(space: SpaceWindowIdentity) {
	try {
		return spaceWindowLabel(space);
	} catch {
		return undefined;
	}
}

function selectOwner(
	observations: readonly SpaceOwnerObservation[],
	currentWindowLabel: string,
	space: SpaceWindowIdentity | undefined,
): string | undefined {
	const mounted = observations
		.filter((observation) => observation.mounted)
		.sort(
			(left, right) =>
				Number(right.active) - Number(left.active) ||
				Number(right.windowLabel === currentWindowLabel) -
					Number(left.windowLabel === currentWindowLabel) ||
				left.windowLabel.localeCompare(right.windowLabel),
		)[0]?.windowLabel;
	if (mounted || !space) return mounted;
	// No window shows the Space: the one that mounts it on selection owns it,
	// the Space's own window first. Every window picks the same one.
	const home = homeWindowLabel(space);
	return observations
		.map((observation) => observation.windowLabel)
		.filter((windowLabel) => hostsSpace(space, windowLabel))
		.sort(
			(left, right) =>
				Number(right === home) - Number(left === home) ||
				left.localeCompare(right),
		)[0];
}

/** Resolve the one window that presents a Space without retaining a second
 * Space registry. A mounted window wins, an active mount over a warm one;
 * otherwise a window that can mount it. Ties are deterministic. */
export async function resolveSpaceOwner(
	spaceId: string,
	dependencies: SpaceOwnerCollector = collector,
	timeoutMs = SPACE_OWNER_COLLECTION_TIMEOUT_MS,
): Promise<string | undefined> {
	const currentWindowLabel = dependencies.currentWindowLabel();
	const local = dependencies.readLocal(spaceId);
	if (local.mounted && local.active) return currentWindowLabel;
	const { samples } = await collectWindowSamples(
		{
			currentWindowLabel: () => dependencies.currentWindowLabel(),
			listWindowLabels: async () =>
				(await dependencies.listWindowLabels()).filter(
					isDesktopWorkspaceWindowLabel,
				),
			readLocal: () => local,
			listenResponse: (listener) => dependencies.listenResponse(listener),
			emitRequest: (windowLabel, request: SpaceOwnerRequest) =>
				dependencies.emitRequest(windowLabel, request),
		},
		(value) => {
			const response = parseOwnerResponse(value);
			return response?.sample.spaceId === spaceId ? response : undefined;
		},
		timeoutMs,
		(requestId, replyWindowLabel) => ({
			requestId,
			replyWindowLabel,
			spaceId,
		}),
	);
	return selectOwner(
		[...samples.values()],
		currentWindowLabel,
		dependencies.readSpace(spaceId),
	);
}

export async function installCliSpaceOwnerReporter(): Promise<UnlistenFn> {
	return listenWhenReady<unknown>(SPACE_OWNER_REQUEST_EVENT, (event) => {
		const request = parseOwnerRequest(event.payload);
		if (!request) return;
		void emitTo(
			{ kind: "WebviewWindow", label: request.replyWindowLabel },
			SPACE_OWNER_RESPONSE_EVENT,
			{
				requestId: request.requestId,
				sample: localObservation(request.spaceId),
			},
		).catch(() => undefined);
	});
}

export interface CliSpaceOwnerRoutingDependencies {
	currentWindowLabel(): string;
	activeSpaceId(): string;
	resolveOwner(spaceId: string): Promise<string | undefined>;
	forward(windowLabel: string, request: CliRequest): Promise<void>;
	/** The label of the window that alone shows the Space: a popout Space's
	 * own. Nothing for a Space other windows show, and for one that is gone. */
	ownWindowLabel(spaceId: string): string | undefined;
	/** Opens the Space's own window without the keyboard. Answers its label
	 * once it shows the Space, and nothing when it does not in time. */
	openOwnWindow(spaceId: string): Promise<string | undefined>;
	/** Waits until this window shows the Space, as long as an opening may. */
	shownHere(spaceId: string): Promise<void>;
}

/** Opens a Space's own window for a request, without the keyboard, and one
 * that is open is left as it is. Answers its label once it shows the Space.
 * Answers nothing for a Space other windows show, for one that is gone, and
 * when the window does not show the Space within `OWN_WINDOW_WAIT_MS`. */
export function openSpaceOwnWindow(
	spaceId: string,
): Promise<string | undefined> {
	return openPopoutWindowQuietly(spaceId, OWN_WINDOW_WAIT_MS);
}

const routingDependencies: CliSpaceOwnerRoutingDependencies = {
	currentWindowLabel: () => getCurrentWebviewWindow().label,
	activeSpaceId: () => useStore.getState().activeSpaceId,
	resolveOwner: (spaceId) => resolveSpaceOwner(spaceId),
	forward: (windowLabel, request) =>
		emitTo(
			{ kind: "WebviewWindow", label: windowLabel },
			"cli:request",
			request,
		),
	ownWindowLabel: (spaceId) => {
		const space = useStore.getState().spaces.find(({ id }) => id === spaceId);
		return space?.kind === "popout" ? homeWindowLabel(space) : undefined;
	},
	openOwnWindow: openSpaceOwnWindow,
	shownHere: async (spaceId) => {
		await waitForDesktopDockview(spaceId, OWN_WINDOW_WAIT_MS);
	},
};

/** Route before broker claim. The selected owner receives the original request
 * and executes its existing presentation transaction; its claim makes that
 * happen once. Every window receives every request, so one addressed to a
 * window is its alone.
 * A request that runs only where its Space is shown reaches a Space with a
 * window of its own also while that window is closed: the main window opens
 * it and hands the request over, and the others leave the request to main.
 * The Space's own window hears requests while its page still loads, and
 * answers one for its Space once it shows it. */
export async function routeCliRequestToSpaceOwner(
	request: Pick<CliRequest, "reqId" | "action" | "params">,
	dependencies: CliSpaceOwnerRoutingDependencies = routingDependencies,
): Promise<CliSpaceOwnerRoute> {
	const currentWindowLabel = dependencies.currentWindowLabel();
	const { windowLabel } = request.params;
	if (typeof windowLabel === "string" && windowLabel !== currentWindowLabel)
		return { kind: "elsewhere" };
	const spaceId =
		(request.action === "pane.move" &&
		typeof request.params.fromSpaceId === "string"
			? request.params.fromSpaceId.trim()
			: resolveCliSpaceId(request.params)) ??
		(request.action === "hmux.create"
			? dependencies.activeSpaceId()
			: undefined);
	if (!spaceId) return { kind: "local" };
	const ownWindow = dependencies.ownWindowLabel(spaceId);
	const local = async (): Promise<CliSpaceOwnerRoute> => {
		if (ownWindow === currentWindowLabel) await dependencies.shownHere(spaceId);
		return { kind: "local", spaceId };
	};
	if (typeof windowLabel === "string") return local();
	let owner = await dependencies.resolveOwner(spaceId);
	// Only the Space's own window shows it. Another window that holds it has
	// a copy that a pane lookup left mounted there (dock.ts), which nobody sees.
	if (
		ownWindow &&
		owner !== ownWindow &&
		RUNS_ONLY_WHERE_SHOWN.has(request.action)
	) {
		// The app hands a request to its windows only while the main window is
		// open (src-tauri/src/server.rs), so that is the one to open another.
		if (currentWindowLabel !== MAIN_WINDOW_LABEL) return { kind: "elsewhere" };
		owner = await dependencies.openOwnWindow(spaceId);
		// The window stays open: the same request runs there the next time.
		if (!owner) throw spaceWindowOpeningError(spaceId);
	}
	if (!owner || owner === currentWindowLabel) return local();
	await dependencies.forward(owner, {
		reqId: request.reqId,
		action: request.action,
		params: {
			...request.params,
			...(request.action === "pane.move" ? {} : { spaceId }),
			windowLabel: owner,
		},
	});
	return { kind: "elsewhere" };
}
