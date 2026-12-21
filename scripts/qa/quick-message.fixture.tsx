// The quick message box (#3098) over a made-up main window: the production
// box with the state a main window would send it. Nothing is sent anywhere.
import { useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { FileDropArea } from "@/components/files/FileDropArea";
import { QuickMessageBox } from "@/components/quickMessage/QuickMessageBox";
import { QuickMessageFrame } from "@/components/quickMessage/QuickMessageParts";
import { useQuickMessageMirror } from "@/components/quickMessage/useQuickMessageMirror";
import type { QuickMessageState, QuickRecipient } from "@/lib/quickMessage/quickMessageProtocol";
import "@/index.css";

const asked = new URLSearchParams(location.search).get("scene") ?? "chosen";
// A short scene is a window the display had no room for the box in: the
// box scrolls in it, shown scrolled to its end, with the files or the list.
const short = asked.startsWith("short");
const scene = asked === "short" ? "files" : asked === "short-picker" ? "picker" : asked;

const recipients: QuickRecipient[] = [
	{ id: "local\nlead-review", name: "lead-review", provider: "claude", waits: true, kind: "message", files: true },
	{ id: "local\ncache-fixer", name: "cache-fixer", detail: "This computer", waits: false, kind: "message", files: true },
	{ id: "studio\ncache-fixer", name: "cache-fixer", detail: "studio-2", waits: true, kind: "message", files: true },
	{ id: "local\nrelease-notes", name: "release-notes", waits: false, kind: "first", files: false },
	{ id: "local\ndocs-writer", name: "docs-writer", provider: "claude", waits: false, kind: "opensInDure", files: false },
];

const words = "Can you check why the nightly cache refresh takes twice as long since Tuesday?";
const files = [
	{ id: "file-1", fileName: "refresh-timings.csv", mediaType: "text/csv", bytes: 18_432 },
	{ id: "file-2", fileName: "profile.png", mediaType: "image/png", bytes: 241_664 },
];

const state: QuickMessageState = {
	host: "qa-host",
	rev: 1,
	recipients,
	chosen: scene === "none" ? null : "local\nlead-review",
	draft:
		scene === "none"
			? null
			: {
					body: words,
					files: scene === "files" ? files : [],
					sending: scene === "sending",
					...(scene === "refused" ? { notice: { reason: "denied" } } : {}),
				},
	applied: { from: "", seq: 0 },
};

/** The box as its window draws it, told `state` once. It stands in for the
 * window without the window's hook, so nothing closes it: not Esc, and not
 * the capture page losing the focus, which closes the real box. */
function Box() {
	const session = useQuickMessageMirror({
		me: "qa-box",
		tell: (ask) => console.info("[quick-message fixture]", ask.kind),
		hide: () => {},
	});
	const { receive } = session;
	useLayoutEffect(() => receive(state), [receive]);
	return <QuickMessageBox session={session} shown={1} />;
}

createRoot(document.getElementById("root") as HTMLElement).render(
	<div className="h-full bg-muted">
		<div className={short ? "h-32 border-b border-dashed border-foreground/40" : "h-full"}>
			<QuickMessageFrame>
				<FileDropArea>
					<Box />
				</FileDropArea>
			</QuickMessageFrame>
		</div>
	</div>,
);

/** Keeps the short window scrolled to the box's end. The box goes on growing
 * after its first frame (its words wrap, its files and the list arrive), and
 * a single scroll made then stopped short of the end, so the end is taken
 * again each time the frame's content changes size. */
const toEnd = () => {
	const frame = document.querySelector<HTMLElement>('[data-slot="quick-message-frame"]');
	const content = frame?.firstElementChild;
	if (!frame || !content) {
		requestAnimationFrame(toEnd);
		return;
	}
	new ResizeObserver(() => {
		frame.scrollTop = frame.scrollHeight;
	}).observe(content);
};

if (scene === "picker") {
	// As the person presses the recipient: the list opens under the box.
	const open = () => {
		const button = document.querySelector<HTMLButtonElement>('button[aria-haspopup="listbox"]');
		if (!button) {
			requestAnimationFrame(open);
			return;
		}
		button.click();
	};
	requestAnimationFrame(open);
}
if (short) requestAnimationFrame(toEnd);
