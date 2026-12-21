// The quick message box (#3098) over a made-up main window: the production
// box with the state a main window would send it. Nothing is sent anywhere.
import { useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { FileDropArea } from "@/components/files/FileDropArea";
import { QuickMessageBox } from "@/components/quickMessage/QuickMessageBox";
import { useQuickMessageMirror } from "@/components/quickMessage/useQuickMessageMirror";
import type { QuickMessageState, QuickRecipient } from "@/lib/quickMessage/quickMessageProtocol";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "chosen";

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

/** The box as its window draws it, told `state` once. */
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
	<div className="min-h-screen bg-muted text-foreground">
		<div className="p-3">
			<FileDropArea>
				<Box />
			</FileDropArea>
		</div>
	</div>,
);

if (scene === "picker") {
	// As the person presses the recipient: the list opens under the box.
	const open = () => {
		const button = document.querySelector<HTMLButtonElement>('button[aria-haspopup="listbox"]');
		if (button) button.click();
		else requestAnimationFrame(open);
	};
	requestAnimationFrame(open);
}
