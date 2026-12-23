/**
 * Where this app's phone connection lives (#1246, design v2 4.1–4.3).
 *
 * The app's host task publishes it from Rust (`src-tauri/src/hub/host_state.rs`)
 * through `hub_host_state` and the `hub://host-state` event. Settings → Mobile
 * reads it. The task is its only writer; this module only reads the payload.
 */

/**
 * Who serves the phones. The app hosts no hub of its own.
 * - `waiting`: nothing yet. The host task has not said whose the phones are,
 *   an earlier version's phone connection is on its way to the backend, or the
 *   backend's hub is another app's.
 * - `backend`: the Dure backend hosts the hub.
 */
type HubRoute = "waiting" | "backend";

/** Why phones cannot connect. Each cause has one action, or none while the
 *  backend goes on trying by itself (`HUB_NOTICE_ACTION`). */
export type HubHostNotice =
	| { cause: "copied" }
	| { cause: "broken"; reason: string }
	| { cause: "backend_unsupported" }
	| { cause: "handover_failed"; reason: string }
	| { cause: "lock_failed"; file: string; reason: string }
	| { cause: "mutes_unreadable"; reason: string };

export interface HubHostState {
	route: HubRoute;
	notice: HubHostNotice | null;
}

/** What the person can do about a notice. `hub_host_act` takes it. */
export type HubHostAction =
	| "turn_on_here"
	| "start_over"
	| "use_this_apps_backend"
	| "try_again";

export const HUB_NOTICE_ACTION: Record<HubHostNotice["cause"], HubHostAction | null> =
	{
		copied: "turn_on_here",
		broken: "start_over",
		backend_unsupported: "use_this_apps_backend",
		handover_failed: "try_again",
		lock_failed: null,
		mutes_unreadable: null,
	};

/** The state before the host task says anything. */
export const WAITING_HOST: HubHostState = { route: "waiting", notice: null };

const ROUTES: readonly HubRoute[] = ["waiting", "backend"];

/**
 * The published state, read from an unchecked payload. Anything this build
 * does not know reads as `waiting` with no notice: nothing is offered that
 * might not be served.
 */
export function readHubHostState(payload: unknown): HubHostState {
	if (typeof payload !== "object" || payload === null) return WAITING_HOST;
	const { route, notice } = payload as { route?: unknown; notice?: unknown };
	if (!ROUTES.includes(route as HubRoute)) return WAITING_HOST;
	return { route: route as HubRoute, notice: readNotice(notice) };
}

function readNotice(notice: unknown): HubHostNotice | null {
	if (typeof notice !== "object" || notice === null) return null;
	const { cause, reason, file } = notice as {
		cause?: unknown;
		reason?: unknown;
		file?: unknown;
	};
	switch (cause) {
		case "copied":
		case "backend_unsupported":
			return { cause };
		case "broken":
		case "handover_failed":
		case "mutes_unreadable":
			return typeof reason === "string" ? { cause, reason } : null;
		case "lock_failed":
			return typeof reason === "string" && typeof file === "string"
				? { cause, file, reason }
				: null;
		default:
			return null;
	}
}
