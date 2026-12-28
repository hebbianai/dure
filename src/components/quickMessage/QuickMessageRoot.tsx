import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useRef, useState } from "react";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { FileDropArea } from "@/components/files/FileDropArea";
import { QuickMessageBox } from "@/components/quickMessage/QuickMessageBox";
import { QuickMessageFrame } from "@/components/quickMessage/QuickMessageParts";
import { useQuickMessageWindow } from "@/components/quickMessage/useQuickMessageWindow";
import { useAppLanguage } from "@/components/settings/useAppLanguage";
import { t } from "@/lib/i18n";
import { quickMessagePicture, quickMessageResize } from "@/lib/ipc/quickMessage";
import { nativeWindowTitle } from "@/lib/platform/windowAppearance";
import { useRootDarkClass } from "@/lib/theme/themePreference";
import { startWebviewKeyboardFocus } from "@/lib/workspace/window/windows";

/** The quick message box's window (#3098): a small transparent floating
 * window the native side shows by the person's shortcut. It starts none of
 * a full window's services and keeps nothing: its look and language come
 * from the app's saved settings, read again each time it is shown, and its
 * draft from the main window. */
export function QuickMessageRoot() {
	useRootDarkClass();
	const lang = useAppLanguage();
	useEffect(() => startWebviewKeyboardFocus(), []);
	const title = t("app.quickMessage.title");
	useEffect(() => {
		getCurrentWindow()
			.setTitle(nativeWindowTitle(title))
			.catch(() => {});
	}, [title]);
	const { fontSize, lineHeight } = useChatContentTypography();

	// Above what a language change draws again: the box's run, its words and
	// the count of its edits stay.
	const [me] = useState(() => crypto.randomUUID());
	// Said by the native side when it builds the window where the desktop
	// draws no see-through windows (X11 with no compositor).
	const [opaque] = useState(() => new URLSearchParams(window.location.search).has("opaque"));
	const { session, shown, opening, taking, microphone, takesIn, held } = useQuickMessageWindow(me);

	// The window is as tall as the box, or as the display has room for: the
	// page then scrolls. The node watched is the box at its whole height,
	// whatever the window's, so only a change of the box asks again; it is
	// never drawn again, so the window follows the box after a language
	// loads too.
	const content = useRef<HTMLDivElement>(null);
	useEffect(() => {
		const node = content.current;
		if (!node || typeof ResizeObserver === "undefined") return;
		let height = 0;
		const observer = new ResizeObserver(() => {
			const next = Math.ceil(node.getBoundingClientRect().height);
			if (next === height) return;
			height = next;
			quickMessageResize(next).catch(() => {});
		});
		observer.observe(node);
		return () => observer.disconnect();
	}, []);

	return (
		<QuickMessageFrame content={content} style={{ fontSize, lineHeight }} opaque={opaque} onPressOutside={session.hide}>
			<FileDropArea key={lang}>
				<QuickMessageBox
					session={session}
					shown={shown}
					opening={opening}
					picture={quickMessagePicture}
					onTaking={taking}
					onMicrophone={microphone}
					takesIn={takesIn}
					onSendHeld={held}
				/>
			</FileDropArea>
		</QuickMessageFrame>
	);
}
