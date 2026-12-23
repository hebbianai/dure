// The quick message box (#3098) over a made-up main window: the production
// box with the state a main window would send it. Nothing is sent anywhere,
// and no picture is taken of anything: the system's part is made up too.
import { useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { FileDropArea } from "@/components/files/FileDropArea";
import { QuickMessageBox } from "@/components/quickMessage/QuickMessageBox";
import { QuickMessageFrame, quickPictureLabel } from "@/components/quickMessage/QuickMessageParts";
import { useQuickMessageMirror } from "@/components/quickMessage/useQuickMessageMirror";
import { t } from "@/lib/i18n";
import { boxPictures, type QuickPictureOf, type QuickPicturePort } from "@/lib/quickMessage/quickMessagePicture";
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

// The picture scenes: the button's name for a window and for the screen,
// a picture in the draft alone and beside a pasted one and a file, and the
// lines for a picture not taken.
const shot = { id: "file-shot", fileName: "screen-2026-12-23-170409.png", mediaType: "image/png", bytes: 412_672 };
const pasted = { id: "file-pasted", fileName: "image.png", mediaType: "image/png", bytes: 96_256 };
const pictured = scene === "picture-taken" ? [shot] : scene === "picture-pasted" ? [shot, pasted, files[0]] : null;
const pictureOf: QuickPictureOf = scene === "picture-screen" ? { kind: "screen" } : { kind: "window", app: "Timetable" };
const picture: QuickPicturePort = {
	target: async () => pictureOf,
	take: async () => (scene === "picture-failed" ? "failed" : "notAsked"),
	ask: async () => false,
	openSettings: () => {},
};

/** A made-up window or chart, drawn here, the size the box keeps of a file. */
function drawn(width: number, height: number, chart: boolean): string {
	const canvas = document.createElement("canvas");
	canvas.width = width;
	canvas.height = height;
	const pen = canvas.getContext("2d");
	if (!pen) return "";
	const box = (fill: string, x: number, y: number, w: number, h: number) => {
		pen.fillStyle = fill;
		pen.fillRect(Math.round(x * width), Math.round(y * height), Math.round(w * width), Math.round(h * height));
	};
	box("#f7f6f3", 0, 0, 1, 1);
	if (chart) {
		[0.42, 0.63, 0.3, 0.78, 0.55].forEach((tall, at) => box("#b9b6ae", 0.14 + at * 0.16, 0.86 - tall * 0.7, 0.1, tall * 0.7));
		box("#8e8b84", 0.1, 0.86, 0.82, 0.012);
		return canvas.toDataURL("image/png");
	}
	box("#e7e5df", 0, 0, 1, 0.1);
	box("#eeece7", 0, 0.1, 0.22, 0.9);
	for (let row = 0; row < 5; row += 1) box("#cfccc5", 0.04, 0.18 + row * 0.11, 0.13 - (row % 2) * 0.03, 0.035);
	for (let column = 0; column < 4; column += 1) {
		box("#dedbd4", 0.27 + column * 0.18, 0.16, 0.15, 0.04);
		for (let row = 0; row < 4; row += 1) {
			const busy = (column * 3 + row * 5) % 4 === 0;
			box(busy ? "#8e8b84" : "#e9e7e1", 0.27 + column * 0.18, 0.26 + row * 0.17, 0.15, 0.13);
		}
	}
	return canvas.toDataURL("image/png");
}
if (pictured) {
	boxPictures.keep(shot.id, drawn(256, 160, false));
	boxPictures.keep(pasted.id, drawn(192, 192, true));
}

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
					files: pictured ?? (scene === "files" ? files : []),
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
	return <QuickMessageBox session={session} shown={1} picture={picture} />;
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
if (scene.startsWith("picture")) {
	/** Does `then` with the box's button named `name`, once it is drawn. */
	const withButton = (name: string, then: (button: HTMLButtonElement) => void) => {
		const button = [...document.querySelectorAll("button")].find(
			(each) => each.getAttribute("aria-label") === name || each.textContent === name,
		);
		if (button) then(button);
		else requestAnimationFrame(() => withButton(name, then));
	};
	withButton(quickPictureLabel(pictureOf), (button) => {
		// The pointer comes to the button, so it says its name; or the person
		// presses it, and the system takes no picture.
		if (scene === "picture" || scene === "picture-screen") {
			button.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, pointerType: "mouse" }));
			return;
		}
		if (pictured) return;
		button.click();
		if (scene === "picture-denied") {
			withButton(t("app.quickMessage.picture.continue"), (goOn) => goOn.click());
		}
	});
}
if (short) requestAnimationFrame(toEnd);
