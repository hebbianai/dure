/**
 * Where this app's phone connection lives (#1246, design v2 4.1–4.3).
 *
 * The app's host task publishes it from Rust (`src-tauri/src/hub/host_state.rs`)
 * through `hub_host_state` and the `hub://host-state` event. Settings → Mobile
 * reads it. The task is its only writer; this module only reads the payload.
 */

/**
 * Who serves the phones.
 * - `in_app`: this app hosts the hub itself, as every release did.
 * - `moving`: the app is handing its phone connection to the backend.
 * - `backend`: handed over. The Dure backend hosts the hub.
 */
type HubRoute = "in_app" | "moving" | "backend";

/** Why phones cannot connect. Each cause has one action (`HUB_NOTICE_ACTION`). */
export type HubHostNotice =
	| { cause: "copied" }
	| { cause: "broken"; reason: string }
	| { cause: "backend_unsupported" }
	| { cause: "handover_failed"; reason: string };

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

export const HUB_NOTICE_ACTION: Record<HubHostNotice["cause"], HubHostAction> =
	{
		copied: "turn_on_here",
		broken: "start_over",
		backend_unsupported: "use_this_apps_backend",
		handover_failed: "try_again",
	};

/** The state before the host task says anything: the app hosts, as always. */
export const IN_APP_HOST: HubHostState = { route: "in_app", notice: null };

const ROUTES: readonly HubRoute[] = ["in_app", "moving", "backend"];

/**
 * The published state, read from an unchecked payload. Anything this build
 * does not know reads as `in_app` with no notice, which draws the page as it
 * has always been drawn.
 */
export function readHubHostState(payload: unknown): HubHostState {
	if (typeof payload !== "object" || payload === null) return IN_APP_HOST;
	const { route, notice } = payload as { route?: unknown; notice?: unknown };
	if (!ROUTES.includes(route as HubRoute)) return IN_APP_HOST;
	return { route: route as HubRoute, notice: readNotice(notice) };
}

function readNotice(notice: unknown): HubHostNotice | null {
	if (typeof notice !== "object" || notice === null) return null;
	const { cause, reason } = notice as { cause?: unknown; reason?: unknown };
	switch (cause) {
		case "copied":
		case "backend_unsupported":
			return { cause };
		case "broken":
		case "handover_failed":
			return typeof reason === "string" ? { cause, reason } : null;
		default:
			return null;
	}
}
