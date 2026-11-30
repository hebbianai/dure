import { emitTo } from "@tauri-apps/api/event";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { emitWhenReady, listenWhenReady } from "@/lib/platform/tauriBridge";
import type { MirroredAgentRuntime } from "@/lib/sessions/runtime/mirroredAgentRuntime";
import type { SessionAgentRuntimeSample } from "@/lib/sessions/runtime/sampledSessionAgentRuntimeObservations";

const AGENT_SESSION_SOURCE_WINDOW_PARAM = "sourceWindow";
const AGENT_SESSION_SOURCE_PANE_PARAM = "sourcePane";
const AGENT_SESSION_SOURCE_CHANGED_EVENT =
	"dure://agent-session/source-window-changed";
const AGENT_SESSION_SOURCE_PRESENCE_EVENT =
	"dure:agent-session-source-presence-changed";
const AGENT_SESSION_RUNTIME_STATE_EVENT =
	"dure://agent-session/runtime-state-changed";
const MIRRORED_AGENT_RUNTIME_EVENT = "dure://agent-session/mirrored-runtime";
const MIRRORED_AGENT_RUNTIME_REQUESTED_EVENT =
	"dure://agent-session/mirrored-runtime-requested";
/** Tauri's own event, delivered to every listener that targets the window. */
const WINDOW_DESTROYED_EVENT = "tauri://destroyed";
const DEFAULT_AGENT_SESSION_SOURCE_WINDOW_LABEL = "main";

export interface AgentSessionSource {
	windowLabel: string;
	paneOwnerId?: string;
}

interface StoredAgentSessionSource extends AgentSessionSource {
	open?: boolean;
}

interface AgentSessionSourceChangedPayload {
	agentId: string;
	sourceWindowLabel: string;
	sourcePaneOwnerId?: string;
}

export interface AgentSessionSourceBackend {
	emitChanged(
		targetWindowLabel: string,
		payload: AgentSessionSourceChangedPayload,
	): Promise<void>;
	listenChanged(listener: (payload: unknown) => void): Promise<() => void>;
}

export interface AgentSessionRuntimeStateBackend {
	emitState(
		targetWindowLabel: string,
		payload: SessionAgentRuntimeSample,
	): Promise<void>;
	listenState(listener: (payload: unknown) => void): Promise<() => void>;
}

/** What the main window vouches for, sent to every window, and a window's
 * request for it. */
export interface MirroredAgentRuntimeBackend {
	emitRuntime(payload: MirroredAgentRuntime): Promise<void>;
	listenRuntime(listener: (payload: unknown) => void): Promise<() => void>;
	emitRequest(): Promise<void>;
	listenRequests(listener: () => void): Promise<() => void>;
	/** Each time the main window is destroyed. */
	listenMainWindowDestroyed(listener: () => void): Promise<() => void>;
}

const backend: AgentSessionSourceBackend = {
	emitChanged: (targetWindowLabel, payload) =>
		emitTo(
			{ kind: "WebviewWindow", label: targetWindowLabel },
			AGENT_SESSION_SOURCE_CHANGED_EVENT,
			payload,
		),
	listenChanged: (listener) =>
		listenWhenReady<unknown>(AGENT_SESSION_SOURCE_CHANGED_EVENT, (event) =>
			listener(event.payload),
		),
};

const runtimeStateBackend: AgentSessionRuntimeStateBackend = {
	emitState: (targetWindowLabel, payload) =>
		emitTo(
			{ kind: "WebviewWindow", label: targetWindowLabel },
			AGENT_SESSION_RUNTIME_STATE_EVENT,
			payload,
		),
	listenState: (listener) =>
		listenWhenReady<unknown>(AGENT_SESSION_RUNTIME_STATE_EVENT, (event) =>
			listener(event.payload),
		),
};

const mirroredRuntimeBackend: MirroredAgentRuntimeBackend = {
	emitRuntime: (payload) =>
		emitWhenReady(MIRRORED_AGENT_RUNTIME_EVENT, payload),
	listenRuntime: (listener) =>
		listenWhenReady<unknown>(MIRRORED_AGENT_RUNTIME_EVENT, (event) =>
			listener(event.payload),
		),
	emitRequest: () =>
		emitTo(
			{
				kind: "WebviewWindow",
				label: DEFAULT_AGENT_SESSION_SOURCE_WINDOW_LABEL,
			},
			MIRRORED_AGENT_RUNTIME_REQUESTED_EVENT,
		),
	listenRequests: (listener) =>
		listenWhenReady<unknown>(MIRRORED_AGENT_RUNTIME_REQUESTED_EVENT, () =>
			listener(),
		),
	listenMainWindowDestroyed: (listener) =>
		listenWhenReady<unknown>(WINDOW_DESTROYED_EVENT, () => listener(), {
			target: {
				kind: "WebviewWindow",
				label: DEFAULT_AGENT_SESSION_SOURCE_WINDOW_LABEL,
			},
		}),
};

function validIdentifier(value: unknown, maximumLength = 512): value is string {
	if (
		typeof value !== "string" ||
		value.length === 0 ||
		value.length > maximumLength
	) {
		return false;
	}
	for (const character of value) {
		const codePoint = character.codePointAt(0) ?? 0;
		if (codePoint <= 0x1f || codePoint === 0x7f) return false;
	}
	return true;
}

/** A Host runtime state another window sent: its generation and revision
 * fence every later write. */
function isRuntimeState(value: unknown): value is HmuxAgentRuntimeState {
	if (!value || typeof value !== "object") return false;
	const { terminalEpoch, revision } = value as Record<string, unknown>;
	return (
		validIdentifier(terminalEpoch) &&
		typeof revision === "string" &&
		/^\d{1,20}$/.test(revision)
	);
}

function isRuntimeSample(value: unknown): value is SessionAgentRuntimeSample {
	if (!value || typeof value !== "object") return false;
	const { sessionId, state } = value as Record<string, unknown>;
	return validIdentifier(sessionId) && isRuntimeState(state);
}

/** Ends a listener that may still be registering. */
function disposableListener(registration: Promise<() => void>): () => void {
	let disposed = false;
	let stop: (() => void) | undefined;
	void registration
		.then((unlisten) => {
			if (disposed) unlisten();
			else stop = unlisten;
		})
		.catch(() => {});
	return () => {
		disposed = true;
		stop?.();
	};
}

function sourceStorageKey(agentId: string): string {
	return `dure:agent-session-source:${agentId}`;
}

function notifyPresenceChanged(agentId: string): void {
	window.dispatchEvent(
		new CustomEvent(AGENT_SESSION_SOURCE_PRESENCE_EVENT, {
			detail: { agentId },
		}),
	);
}

export function normalizeAgentSessionSourceWindowLabel(value: unknown): string {
	return validIdentifier(value, 128)
		? value
		: DEFAULT_AGENT_SESSION_SOURCE_WINDOW_LABEL;
}

export function normalizeAgentSessionSourcePaneOwnerId(
	value: unknown,
): string | undefined {
	return validIdentifier(value) ? value : undefined;
}

function normalizedSource(source: AgentSessionSource): AgentSessionSource {
	const paneOwnerId = normalizeAgentSessionSourcePaneOwnerId(
		source.paneOwnerId,
	);
	return {
		windowLabel: normalizeAgentSessionSourceWindowLabel(source.windowLabel),
		...(paneOwnerId ? { paneOwnerId } : {}),
	};
}

export function agentSessionSourceFromSearch(
	search: string,
): AgentSessionSource {
	const params = new URLSearchParams(search);
	return normalizedSource({
		windowLabel: params.get(AGENT_SESSION_SOURCE_WINDOW_PARAM) ?? "main",
		paneOwnerId: params.get(AGENT_SESSION_SOURCE_PANE_PARAM) ?? undefined,
	});
}

/** The URL parameters agentSessionSourceFromSearch reads back. */
export function agentSessionSourceSearchParams(
	source: AgentSessionSource,
): Array<[string, string]> {
	const { windowLabel, paneOwnerId } = normalizedSource(source);
	const params: Array<[string, string]> = [
		[AGENT_SESSION_SOURCE_WINDOW_PARAM, windowLabel],
	];
	if (paneOwnerId) params.push([AGENT_SESSION_SOURCE_PANE_PARAM, paneOwnerId]);
	return params;
}

export function rememberAgentSessionSource(
	agentId: string,
	source: AgentSessionSource,
): void {
	const normalized = normalizedSource(source);
	try {
		const previous = parseStoredSource(
			localStorage.getItem(sourceStorageKey(agentId)),
		);
		const open = Boolean(
			previous?.open &&
				previous.windowLabel === normalized.windowLabel &&
				previous.paneOwnerId === normalized.paneOwnerId,
		);
		localStorage.setItem(
			sourceStorageKey(agentId),
			JSON.stringify({ ...normalized, open }),
		);
		notifyPresenceChanged(agentId);
	} catch {
		// The URL and live event remain authoritative when storage is unavailable.
	}
}

function parseStoredSource(
	value: string | null,
): StoredAgentSessionSource | undefined {
	if (!value) return undefined;
	try {
		const parsed = JSON.parse(value) as Record<string, unknown>;
		if (!validIdentifier(parsed.windowLabel, 128)) return undefined;
		return {
			...normalizedSource({
				windowLabel: parsed.windowLabel,
				paneOwnerId: normalizeAgentSessionSourcePaneOwnerId(
					parsed.paneOwnerId,
				),
			}),
			open: parsed.open === true,
		};
	} catch {
		// Before exact-pane routing, this key contained only the source label.
		return validIdentifier(value, 128) ? { windowLabel: value } : undefined;
	}
}

export function setAgentSessionSourceOpen(
	agentId: string,
	source: AgentSessionSource,
	open: boolean,
): void {
	try {
		localStorage.setItem(
			sourceStorageKey(agentId),
			JSON.stringify({ ...normalizedSource(source), open }),
		);
		notifyPresenceChanged(agentId);
	} catch {
		// A source pane can still recover by opening or focusing the native window.
	}
}

export function agentSessionSourceIsOpen(
	agentId: string,
	source: AgentSessionSource,
): boolean {
	try {
		const stored = parseStoredSource(
			localStorage.getItem(sourceStorageKey(agentId)),
		);
		const normalized = normalizedSource(source);
		return Boolean(
			stored?.open &&
				stored.windowLabel === normalized.windowLabel &&
				stored.paneOwnerId === normalized.paneOwnerId,
		);
	} catch {
		return false;
	}
}

export function subscribeAgentSessionSourcePresence(
	agentId: string,
	listener: () => void,
): () => void {
	const storageKey = sourceStorageKey(agentId);
	const onStorage = (event: StorageEvent) => {
		if (event.key === storageKey) listener();
	};
	const onLocal = (event: Event) => {
		if ((event as CustomEvent).detail?.agentId === agentId) listener();
	};
	window.addEventListener("storage", onStorage);
	window.addEventListener(AGENT_SESSION_SOURCE_PRESENCE_EVENT, onLocal);
	return () => {
		window.removeEventListener("storage", onStorage);
		window.removeEventListener(AGENT_SESSION_SOURCE_PRESENCE_EVENT, onLocal);
	};
}

export function currentAgentSessionSource(
	agentId: string,
	fallback: AgentSessionSource,
): AgentSessionSource {
	try {
		const remembered = parseStoredSource(
			localStorage.getItem(sourceStorageKey(agentId)),
		);
		if (remembered) return normalizedSource(remembered);
	} catch {
		// Fall through to the per-window URL/event value.
	}
	return normalizedSource(fallback);
}

export async function publishAgentSessionSource(
	targetWindowLabel: string,
	agentId: string,
	source: AgentSessionSource,
	transport: AgentSessionSourceBackend = backend,
): Promise<void> {
	const normalized = normalizedSource(source);
	rememberAgentSessionSource(agentId, normalized);
	await transport.emitChanged(targetWindowLabel, {
		agentId,
		sourceWindowLabel: normalized.windowLabel,
		...(normalized.paneOwnerId
			? { sourcePaneOwnerId: normalized.paneOwnerId }
			: {}),
	});
}

export function subscribeAgentSessionSource(
	agentId: string,
	onChanged: (source: AgentSessionSource) => void,
	transport: AgentSessionSourceBackend = backend,
): () => void {
	return disposableListener(
		transport.listenChanged((candidate) => {
			if (!candidate || typeof candidate !== "object") return;
			const payload = candidate as Record<string, unknown>;
			const paneOwnerId = normalizeAgentSessionSourcePaneOwnerId(
				payload.sourcePaneOwnerId,
			);
			if (
				payload.agentId !== agentId ||
				!validIdentifier(payload.sourceWindowLabel, 128) ||
				("sourcePaneOwnerId" in payload && !paneOwnerId)
			) {
				return;
			}
			const source = normalizedSource({
				windowLabel: payload.sourceWindowLabel,
				paneOwnerId,
			});
			rememberAgentSessionSource(agentId, source);
			onChanged(source);
		}),
	);
}

export function publishAgentSessionRuntimeState(
	targetWindowLabel: string,
	sessionId: string,
	state: HmuxAgentRuntimeState,
	transport: AgentSessionRuntimeStateBackend = runtimeStateBackend,
): Promise<void> {
	return transport.emitState(targetWindowLabel, { sessionId, state });
}

export function subscribeAgentSessionRuntimeState(
	onState: (sessionId: string, state: HmuxAgentRuntimeState) => void,
	transport: AgentSessionRuntimeStateBackend = runtimeStateBackend,
): () => void {
	return disposableListener(
		transport.listenState((candidate) => {
			if (!isRuntimeSample(candidate)) return;
			onState(candidate.sessionId, candidate.state);
		}),
	);
}

/** Sends every window what the main window vouches for now. */
export async function publishMirroredAgentRuntime(
	runtime: MirroredAgentRuntime,
	transport: MirroredAgentRuntimeBackend = mirroredRuntimeBackend,
): Promise<void> {
	await transport.emitRuntime(runtime);
}

/** Follows what the main window vouches for, and asks it for that once
 * listening, so a window opened later does not wait for the next change. */
export function subscribeMirroredAgentRuntime(
	onRuntime: (runtime: MirroredAgentRuntime) => void,
	transport: MirroredAgentRuntimeBackend = mirroredRuntimeBackend,
): () => void {
	return disposableListener(
		transport
			.listenRuntime((candidate) => {
				if (!candidate || typeof candidate !== "object") return;
				const { observed, exitedAgentIds } = candidate as Record<
					string,
					unknown
				>;
				if (
					!Array.isArray(observed) ||
					!observed.every(isRuntimeSample) ||
					!Array.isArray(exitedAgentIds) ||
					!exitedAgentIds.every((agentId) => validIdentifier(agentId))
				) {
					return;
				}
				onRuntime({ observed, exitedAgentIds });
			})
			.then((unlisten) => {
				void transport.emitRequest().catch(() => {});
				return unlisten;
			}),
	);
}

/** Calls back each time the main window is destroyed: from then on nothing
 * vouches for what it published. */
export function subscribeMainWindowDestroyed(
	onDestroyed: () => void,
	transport: MirroredAgentRuntimeBackend = mirroredRuntimeBackend,
): () => void {
	return disposableListener(transport.listenMainWindowDestroyed(onDestroyed));
}

/** Answers each window that asks for what the main window vouches for. */
export function subscribeMirroredAgentRuntimeRequests(
	onRequest: () => void,
	transport: MirroredAgentRuntimeBackend = mirroredRuntimeBackend,
): () => void {
	return disposableListener(transport.listenRequests(onRequest));
}
