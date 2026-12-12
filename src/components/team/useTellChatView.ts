import { useEffect, useState } from "react";
import { type ChatView, sayChatView } from "@/lib/team/chatViews";
import {
	currentWindowIsFocused,
	subscribeCurrentWindowFocus,
} from "@/lib/workspace/window/currentWindowFocus";

const pageShows = () => document.visibilityState === "visible";

/** Tells every window what this window's Channels view shows the person:
 * `view` while the window has their focus and its page shows, and nothing
 * otherwise or once the view is gone. */
export function useTellChatView(view: ChatView | null): void {
	const [focused, setFocused] = useState(currentWindowIsFocused);
	const [visible, setVisible] = useState(pageShows);
	useEffect(() => subscribeCurrentWindowFocus(setFocused), []);
	useEffect(() => {
		const read = () => setVisible(pageShows());
		document.addEventListener("visibilitychange", read);
		return () => document.removeEventListener("visibilitychange", read);
	}, []);
	// Told when what shows changes, not when the same view is drawn again.
	const shown = focused && visible && view ? JSON.stringify(view) : null;
	useEffect(
		() => sayChatView(shown ? (JSON.parse(shown) as ChatView) : null),
		[shown],
	);
	useEffect(() => {
		const gone = () => sayChatView(null);
		window.addEventListener("pagehide", gone);
		return () => {
			window.removeEventListener("pagehide", gone);
			gone();
		};
	}, []);
}
