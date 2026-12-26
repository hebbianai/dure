import { boundedNonEmptyString, isRecord } from "@/lib/payloadGuards";
import { currentWindowLabel } from "@/lib/platform/windowBroadcast";
import { createBroadcast } from "@/lib/state/broadcast";
import { spaceWindowAccepts } from "@/lib/workspace/window/windowLabel";
import type { Space } from "@/types";

/** Whether this window may show `space`. A popout Space lives only in its own
 *  window (`spaceWindowAccepts`): shown by a second one, its panes are in two
 *  places, and they can no longer be returned or moved. A regular Space is not
 *  judged here. Where there is no window to tell apart, as outside the app,
 *  and for a popout Space whose ID can name no window, the page that asks is
 *  the only place that can show it. */
export function thisWindowShows(space: Pick<Space, "id" | "kind">): boolean {
	if (space.kind !== "popout") return true;
	const label = currentWindowLabel();
	if (label === undefined) return true;
	try {
		return spaceWindowAccepts(space, label);
	} catch {
		return true;
	}
}

/** A terminal one window can ask another to open: what `openTerminal` takes,
 *  without what belongs to one window's own creation of it. */
export type SpaceWindowTerminal =
	| { readonly kind: "inherited" }
	| { readonly kind: "local"; readonly cwd?: string }
	| {
			readonly kind: "ssh";
			readonly hostId: string;
			readonly hostName?: string;
			readonly cwd?: string;
	  };

/** What a window asks the window of a Space to do there. It is plain data: the
 *  functions and the panes of the window that asks do not exist in the other
 *  one, which does it with its own (`performSpaceWindowAction`). */
export type SpaceWindowAction =
	| { readonly kind: "focus-pane"; readonly panelId: string }
	| { readonly kind: "open-agent"; readonly agentId: string }
	| { readonly kind: "open-terminal"; readonly terminal: SpaceWindowTerminal }
	| { readonly kind: "open-browser"; readonly url: string }
	| { readonly kind: "open-mobile-simulator" }
	| { readonly kind: "restore-file-pane"; readonly panelId: string };

export interface SpaceWindowRequest {
	readonly spaceId: string;
	/** What that window is to do once it shows the Space. Without it the
	 *  window only comes forward. */
	readonly action?: SpaceWindowAction;
}

const requests = createBroadcast<SpaceWindowRequest>();

/** Asks for the window of a Space that this window does not show, for a
 *  person who goes to that Space from here, and for what they started there
 *  (`action`). The store, which decides what a window shows, cannot open
 *  windows itself: the code that opens them reads the store
 *  (`startSpaceWindowRequests` in windows.ts listens). */
export function requestSpaceWindow(
	spaceId: string,
	action?: SpaceWindowAction,
): void {
	requests.publish(action ? { spaceId, action } : { spaceId });
}

export function onSpaceWindowRequest(
	listener: (request: SpaceWindowRequest) => void,
): () => void {
	return requests.subscribe(listener);
}

/** The event that carries a `SpaceWindowAction` to the window of its Space. */
export const SPACE_WINDOW_ACTION_EVENT = "dure://space-window/action";

const ID_LENGTH = 512;
const TEXT_LENGTH = 8192;

function text(value: unknown): value is string {
	return typeof value === "string" && value.length <= TEXT_LENGTH;
}

function parseTerminal(value: unknown): SpaceWindowTerminal | undefined {
	if (!isRecord(value)) return undefined;
	if (value.kind === "inherited") return { kind: "inherited" };
	if (value.cwd !== undefined && !text(value.cwd)) return undefined;
	const cwd = value.cwd === undefined ? {} : { cwd: value.cwd };
	if (value.kind === "local") return { kind: "local", ...cwd };
	if (
		value.kind !== "ssh" ||
		!boundedNonEmptyString(value.hostId, ID_LENGTH) ||
		(value.hostName !== undefined && !text(value.hostName))
	)
		return undefined;
	return {
		kind: "ssh",
		hostId: value.hostId,
		...(value.hostName === undefined ? {} : { hostName: value.hostName }),
		...cwd,
	};
}

function parseAction(value: unknown): SpaceWindowAction | undefined {
	if (!isRecord(value)) return undefined;
	switch (value.kind) {
		case "focus-pane":
		case "restore-file-pane":
			return boundedNonEmptyString(value.panelId, ID_LENGTH)
				? { kind: value.kind, panelId: value.panelId }
				: undefined;
		case "open-agent":
			return boundedNonEmptyString(value.agentId, ID_LENGTH)
				? { kind: "open-agent", agentId: value.agentId }
				: undefined;
		case "open-terminal": {
			const terminal = parseTerminal(value.terminal);
			return terminal && { kind: "open-terminal", terminal };
		}
		case "open-browser":
			return text(value.url) ? { kind: "open-browser", url: value.url } : undefined;
		case "open-mobile-simulator":
			return { kind: "open-mobile-simulator" };
		default:
			return undefined;
	}
}

/** Reads what another window sent with `SPACE_WINDOW_ACTION_EVENT`, keeping
 *  only what a `SpaceWindowAction` holds. */
export function parseSpaceWindowActionRequest(
	value: unknown,
): Required<SpaceWindowRequest> | undefined {
	if (!isRecord(value) || !boundedNonEmptyString(value.spaceId, ID_LENGTH))
		return undefined;
	const action = parseAction(value.action);
	return action && { spaceId: value.spaceId, action };
}
