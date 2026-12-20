import { useEffect, useState } from "react";
import { useDocumentVisible } from "@/components/common/useDocumentVisible";
import { type ChatView, sayChatView } from "@/lib/team/chatViews";
import {
	currentWindowIsFocused,
	subscribeCurrentWindowFocus,
} from "@/lib/workspace/window/currentWindowFocus";

/** Tells every window what this window's Channels view shows the person:
 * `view` while the window has their focus and its page shows, and nothing
 * otherwise or once the view is gone. Returns whether the person sees the
 * newest message of its conversation now: what is read then, and what the
 * app's alerts leave out (#2970). */
export function useTellChatView(view: ChatView | null): boolean {
	const [focused, setFocused] = useState(currentWindowIsFocused);
	const visible = useDocumentVisible();
	useEffect(() => subscribeCurrentWindowFocus(setFocused), []);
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
	return focused && visible && view?.latest === true;
}
