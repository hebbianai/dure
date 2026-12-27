import { useEffect, useState } from "react";
import { useDocumentVisible } from "@/components/common/useDocumentVisible";
import { type ChatView, chatViewTeller } from "@/lib/team/chatViews";
import {
	currentWindowIsFocused,
	subscribeCurrentWindowFocus,
} from "@/lib/workspace/window/currentWindowFocus";

/** Tells every window what one view of this window shows the person, the
 * Channels view or a conversation of the Work screen: `view` while the
 * window has their focus and its page shows, and nothing otherwise or once
 * the view is gone. Returns what it told: what the person sees now, which
 * the app's alerts leave out and which is read (#2970). */
export function useTellChatView(view: ChatView | null): ChatView | null {
	// Its own, so that two conversations side by side both count as seen.
	const [say] = useState(chatViewTeller);
	const [focused, setFocused] = useState(currentWindowIsFocused);
	const visible = useDocumentVisible();
	useEffect(() => subscribeCurrentWindowFocus(setFocused), []);
	// Told when what shows changes, not when the same view is drawn again.
	const shown = focused && visible && view ? JSON.stringify(view) : null;
	useEffect(
		() => say(shown ? (JSON.parse(shown) as ChatView) : null),
		[say, shown],
	);
	useEffect(() => {
		const gone = () => say(null);
		window.addEventListener("pagehide", gone);
		return () => {
			window.removeEventListener("pagehide", gone);
			gone();
		};
	}, [say]);
	return focused && visible ? view : null;
}
