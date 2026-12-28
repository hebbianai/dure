import type { NativeSecondaryWindowRole } from "@/lib/ipc/core";
import type { Space } from "@/types";

export const MAIN_WINDOW_LABEL = "main";
/** Must match the `win-*` capability globs in src-tauri/capabilities/. */
export const SECONDARY_WINDOW_LABEL_PREFIX = "win-";
export const SOURCE_CONTROL_WINDOW_LABEL = `${SECONDARY_WINDOW_LABEL_PREFIX}source-control`;
/** Must match PRESENTATION_WINDOW_LABEL in src-tauri/src/full_window.rs. */
export const FILE_PRESENTATION_WINDOW_LABEL = `${SECONDARY_WINDOW_LABEL_PREFIX}presentation`;

const WINDOW_LABEL = /^[A-Za-z0-9_-]{1,128}$/;

const POPOUT_WINDOW_LABEL_PREFIX = `${SECONDARY_WINDOW_LABEL_PREFIX}popout-`;

export function popoutWindowLabel(desktopId: string): string {
	const label = `${POPOUT_WINDOW_LABEL_PREFIX}${desktopId}`;
	if (!WINDOW_LABEL.test(label)) {
		throw new Error(`invalid popout window label for desktop ${desktopId}`);
	}
	return label;
}

/** The Space whose popout window has this label, or none for another
 *  window's label. */
export function popoutWindowSpaceId(label: string): string | undefined {
	return label.startsWith(POPOUT_WINDOW_LABEL_PREFIX)
		? label.slice(POPOUT_WINDOW_LABEL_PREFIX.length)
		: undefined;
}

/** One stable window for an agent's large view. */
export function agentSessionWindowLabel(agentId: string): string {
	return `${SECONDARY_WINDOW_LABEL_PREFIX}session-${agentId}`;
}

/** One stable window for an agent's diff review. */
export function diffWindowLabel(agentId: string): string {
	return `${SECONDARY_WINDOW_LABEL_PREFIX}diff-${agentId}`;
}

/** Single frontend label derivation for every Rust secondary window role. */
export function secondaryWindowLabel(role: NativeSecondaryWindowRole): string {
	switch (role.kind) {
		case "popout":
			return popoutWindowLabel(role.desktopId);
		case "diff":
			return diffWindowLabel(role.agentId);
		case "sessionWindow":
			return agentSessionWindowLabel(role.agentId);
		case "sourceControl":
			return SOURCE_CONTROL_WINDOW_LABEL;
		case "presentation":
			return FILE_PRESENTATION_WINDOW_LABEL;
	}
}

/** A full workspace window by its label's shape: main, or `win-<time>-<n>`,
 *  the label the native app mints when a desktop tab is torn out. Any page
 *  may name a window like this, so a native command meant only for full
 *  windows checks the native record instead (src-tauri full_window.rs). */
export function isFullDesktopWindowLabel(label: string): boolean {
	return label === MAIN_WINDOW_LABEL || tornOutWindowOpened(label) !== undefined;
}

const TORN_OUT_WINDOW_LABEL = /^win-(\d+)-(\d+)$/;

/** When a torn-out full window was opened, as its label says: the time and
 * the count the native app minted it with. */
export function tornOutWindowOpened(label: string): readonly [number, number] | undefined {
	const minted = TORN_OUT_WINDOW_LABEL.exec(label);
	return minted ? [Number(minted[1]), Number(minted[2])] : undefined;
}

/** A window that shows agents' panes: a full one, a popout or a session
 *  window. The desktop answers account and login commands only in these
 *  (src-tauri full_window.rs, `holds_panes`). */
export function holdsPanes(label: string): boolean {
	return (
		isFullDesktopWindowLabel(label) ||
		popoutWindowSpaceId(label) !== undefined ||
		label.startsWith(agentSessionWindowLabel(""))
	);
}

export function spaceWindowLabel(
	space: Pick<Space, "id" | "kind">,
): string {
	return space.kind === "popout"
		? popoutWindowLabel(space.id)
		: MAIN_WINDOW_LABEL;
}

/** Whether `label` may present panes into `space`. Every full workspace
 *  window can show any normal Space; a popout Space lives only in its own
 *  popout window. */
export function spaceWindowAccepts(
	space: Pick<Space, "id" | "kind">,
	label: string,
): boolean {
	return space.kind === "popout"
		? label === popoutWindowLabel(space.id)
		: isFullDesktopWindowLabel(label);
}

/** The window a WebView names when it presents into `space` itself: its own
 *  label when it can host the Space, otherwise the Space's canonical window. */
export function presentingWindowLabel(
	space: Pick<Space, "id" | "kind">,
	currentLabel: string,
): string {
	return spaceWindowAccepts(space, currentLabel)
		? currentLabel
		: spaceWindowLabel(space);
}
