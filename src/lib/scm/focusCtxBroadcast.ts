// Cross-window focus context broadcast for the Source Control window's follow
// mode. `focusCtx` is ephemeral live-window state (not persisted), carried from
// the main window to secondary windows over Tauri events with zero localStorage
// writes and no periodic heartbeat/lapse.
import { emitTo } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";
import { disposableListener } from "@/lib/platform/disposableListener";
import { emitWhenReady, listenWhenReady } from "@/lib/platform/tauriBridge";
import { sameFocusContext } from "@/lib/workspace/focusContext";
import { useStore } from "@/store";

/** Single source with store `focusCtx` so added fields are caught at compile time. */
export type FocusCtxSnapshot = NonNullable<
	ReturnType<typeof useStore.getState>["focusCtx"]
>;

const FOCUS_CTX_EVENT = "dure://scm/focus-ctx";
const FOCUS_CTX_REQUESTED_EVENT = "dure://scm/focus-ctx-requested";
const MAIN_WINDOW = { kind: "WebviewWindow", label: "main" } as const;
const WINDOW_DESTROYED_EVENT = "tauri://destroyed";

export interface FocusCtxBroadcastTransport {
	emitFocus(payload: FocusCtxSnapshot | null): Promise<void>;
	listenFocus(listener: (payload: unknown) => void): Promise<() => void>;
	emitRequest(): Promise<void>;
	listenRequests(listener: () => void): Promise<() => void>;
	listenMainWindowDestroyed(listener: () => void): Promise<() => void>;
}

const tauriTransport: FocusCtxBroadcastTransport = {
	emitFocus: (payload) => emitWhenReady(FOCUS_CTX_EVENT, payload),
	listenFocus: (listener) =>
		listenWhenReady<unknown>(FOCUS_CTX_EVENT, ({ payload }) =>
			listener(payload),
		),
	emitRequest: () => emitTo(MAIN_WINDOW, FOCUS_CTX_REQUESTED_EVENT),
	listenRequests: (listener) =>
		listenWhenReady<unknown>(FOCUS_CTX_REQUESTED_EVENT, () => listener()),
	listenMainWindowDestroyed: (listener) =>
		listenWhenReady<unknown>(WINDOW_DESTROYED_EVENT, () => listener(), {
			target: MAIN_WINDOW,
		}),
};

/** Parses an incoming focus context payload (JSON string or object). */
export function parseFocusCtxSnapshot(raw: unknown): FocusCtxSnapshot | null {
	let candidate: unknown = raw;
	if (typeof raw === "string") {
		try {
			candidate = JSON.parse(raw);
		} catch {
			return null;
		}
	}
	if (candidate === null || typeof candidate !== "object") return null;
	const c = candidate as Record<string, unknown>;
	if (typeof c.cwd !== "string" || typeof c.label !== "string") return null;
	if (c.source !== "local" && c.source !== "ssh") return null;
	return {
		key: typeof c.key === "string" ? c.key : undefined,
		agentId: typeof c.agentId === "string" ? c.agentId : undefined,
		cwd: c.cwd,
		source: c.source,
		hostId: typeof c.hostId === "string" ? c.hostId : undefined,
		label: c.label,
	};
}

/** Installed once in the main window to publish focus context changes. */
export function startFocusCtxBroadcast(
	transport: FocusCtxBroadcastTransport = tauriTransport,
): () => void {
	let stopped = false;
	const publish = (ctx: FocusCtxSnapshot | null) => {
		void transport.emitFocus(ctx).catch(() => {});
	};
	publish(useStore.getState().focusCtx);
	const unsubscribe = useStore.subscribe((state, previous) => {
		if (!sameFocusContext(state.focusCtx, previous.focusCtx)) {
			publish(state.focusCtx);
		}
	});
	const stopAnswering = disposableListener(
		transport
			.listenRequests(() => publish(useStore.getState().focusCtx))
			.then((unlisten) => {
				// Re-publish once the request listener is attached so a follower that
				// opened in the startup gap never misses the current focus context.
				if (!stopped) publish(useStore.getState().focusCtx);
				return unlisten;
			}),
	);
	const onPageHide = () => publish(null);
	if (typeof window !== "undefined") {
		window.addEventListener("pagehide", onPageHide);
	}
	return () => {
		stopped = true;
		unsubscribe();
		stopAnswering();
		if (typeof window !== "undefined") {
			window.removeEventListener("pagehide", onPageHide);
		}
		publish(null);
	};
}

/** Subscribes in a secondary window to follow the main window's focus context.
 * State is local to each hook instance so StrictMode or multiple callers never
 * clobber each other on unmount. */
export function useBroadcastFocusCtx(
	transport: FocusCtxBroadcastTransport = tauriTransport,
): FocusCtxSnapshot | null {
	const [ctx, setCtx] = useState<FocusCtxSnapshot | null>(null);
	useEffect(() => {
		let active = true;
		const apply = (next: FocusCtxSnapshot | null) => {
			if (!active) return;
			setCtx((current) => (sameFocusContext(current, next) ? current : next));
		};
		const stopFocus = disposableListener(
			transport
				.listenFocus((payload) => {
					if (payload === null) {
						apply(null);
						return;
					}
					const parsed = parseFocusCtxSnapshot(payload);
					if (parsed) apply(parsed);
				})
				.then((unlisten) => {
					if (active) void transport.emitRequest().catch(() => {});
					return unlisten;
				}),
		);
		const stopDestroyed = disposableListener(
			transport.listenMainWindowDestroyed(() => apply(null)),
		);
		return () => {
			active = false;
			stopFocus();
			stopDestroyed();
		};
	}, [transport]);
	return ctx;
}
