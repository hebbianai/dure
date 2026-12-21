import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useMemo, useRef, useState } from "react";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { FileDropArea } from "@/components/files/FileDropArea";
import { QuickMessageBox, type QuickMessagePort } from "@/components/quickMessage/QuickMessageBox";
import { useAppLanguage } from "@/components/settings/useAppLanguage";
import { t } from "@/lib/i18n";
import {
	onQuickMessageShown,
	onQuickMessageState,
	quickMessageHide,
	quickMessageResize,
	quickMessageTell,
} from "@/lib/ipc/quickMessage";
import { disposableListener } from "@/lib/platform/disposableListener";
import { nativeWindowTitle } from "@/lib/platform/windowAppearance";
import type { QuickMessageIntent, QuickMessageState } from "@/lib/quickMessage/quickMessageProtocol";
import { useRootDarkClass } from "@/lib/theme/themePreference";
import { startWebviewKeyboardFocus } from "@/lib/workspace/window/windows";
import { rehydrateAppStoreFromDurableStorage } from "@/store";

/** How long the box waits for the main window before it says it is opening
 * Dure, and asks again. */
const ASK_AGAIN_MS = 1_000;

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

	const [me] = useState(() => crypto.randomUUID());
	// One after another, so the main window hears the edits in their order.
	const told = useRef(Promise.resolve());
	const port = useMemo<QuickMessagePort>(() => {
		const tell: QuickMessagePort["tell"] = (ask) => {
			const intent = { ...ask, from: me } as QuickMessageIntent;
			told.current = told.current
				.then(() => quickMessageTell(intent))
				.catch((error) => console.warn("[quick-message] could not tell the main window", error));
		};
		return {
			tell,
			hide: () => {
				tell({ kind: "closed" });
				quickMessageHide().catch((error) => console.warn("[quick-message] could not hide", error));
			},
		};
	}, [me]);

	const [state, setState] = useState<QuickMessageState>();
	const [shown, setShown] = useState(0);
	const [waiting, setWaiting] = useState(false);
	const heard = useRef(false);
	useEffect(
		() =>
			disposableListener(
				onQuickMessageState((next) => {
					heard.current = true;
					setWaiting(false);
					setState(next);
				}),
			),
		[],
	);
	useEffect(() => {
		const open = () => {
			heard.current = false;
			setShown((count) => count + 1);
			// What the person changed in the app's settings since.
			void rehydrateAppStoreFromDurableStorage().catch(() => {});
			port.tell({ kind: "opened" });
		};
		const stop = disposableListener(onQuickMessageShown(open));
		if (document.visibilityState === "visible") open();
		const hidden = () => {
			if (document.visibilityState === "hidden") port.tell({ kind: "closed" });
		};
		document.addEventListener("visibilitychange", hidden);
		return () => {
			stop();
			document.removeEventListener("visibilitychange", hidden);
		};
	}, [port]);
	// Until the main window answers this showing, it is asked again.
	useEffect(() => {
		if (shown === 0) return;
		const timer = setInterval(() => {
			if (heard.current) {
				clearInterval(timer);
				return;
			}
			setWaiting(true);
			port.tell({ kind: "opened" });
		}, ASK_AGAIN_MS);
		return () => clearInterval(timer);
	}, [shown, port]);

	// The window is as tall as what it shows.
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
		<FileDropArea key={lang} style={{ fontSize, lineHeight }}>
			{/* Room around the box for its shadow. */}
			<div ref={content} className="p-3 text-foreground">
				<QuickMessageBox me={me} state={state} port={port} shown={shown} opening={waiting} />
			</div>
		</FileDropArea>
	);
}
