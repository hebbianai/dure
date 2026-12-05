import { windowMainView } from "@/lib/sidebar/windowSidebarStore";
import { useStore } from "@/store";

/** The Space this window shows now: the active one while the Spaces deck is
 * in front, none while the Work view covers it. */
export function shownSpaceId(): string | undefined {
	return windowMainView() === "spaces"
		? useStore.getState().activeSpaceId
		: undefined;
}

/** The Space a pane command acts on: the one a window draws by itself (a
 * popout), otherwise the Space shown (shownSpaceId). Behind the Work view no
 * pane is in front of the person, so pane commands and shortcuts find no
 * Space and do nothing; the key passes through. */
export function paneCommandSpaceId(
	targetDesktopId?: string,
): string | undefined {
	return targetDesktopId ?? shownSpaceId();
}
