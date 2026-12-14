import "../src/styles.css";
import { renderSessionScreen, type SessionPanel } from "../src/sessionScreen";
import { projectHome } from "../src/homeProjection";
import { loadHomeViewOptions } from "../src/homeViewPreferences";
import { TERMINAL_KEYS } from "../src/terminalKeys";
import type { AttachedSession } from "../src/ipc";
import { createTerminalPaste } from "../src/terminalPaste";
import { createHomeFixture } from "./homeFixture";
import { mountStructuredTerminal } from "../src/structuredTerminal";
import { viewportFrameRecord } from "@/test/terminalRecordFixtures";
import { RowTermination } from "@/contracts/terminalStateProtocol";
import { publishTranscriptLift } from "../src/transcriptLift";
import { createChatView } from "../src/chatView";
import type { SessionView } from "../src/chat";
import { CHAT_QUEUE_STORAGE_KEY } from "../src/chatQueue";
import { createChatFixture } from "./chatFixture";
import { applyQaLanguage } from "./language";

const query = new URLSearchParams(location.search);
// `&lang=en|ko` sets the phone's language before anything draws.
applyQaLanguage(query);
const model = createHomeFixture();
const options = loadHomeViewOptions();
const groups = projectHome(model, options, Date.now()).groups;
const root = document.getElementById("session-qa")!;
const transcript = document.createElement("div");
transcript.className = "session__terminal";
transcript.style.padding = "16px";
// Exercise the production renderer, gestures and copy path with synthetic frames.
let revision = 0n;
let deliver: ((record: ArrayBuffer) => void) | undefined;
let pending: ArrayBuffer | undefined;
const surface = mountStructuredTerminal(
	transcript,
	{
		attachment_id: "session-qa",
		terminal_epoch: "session-qa",
		through_output_seq: "1",
		state_revision: "1",
		initial_delivery_record_count: 1,
	},
	{
		next: () =>
			new Promise((resolve) => {
				if (pending) {
					const record = pending;
					pending = undefined;
					resolve(record);
				} else deliver = resolve;
			}),
		send: async () => {},
	},
);
let prompt = "";
// `?view=chat` opens the session on its Chat, where a scripted computer
// streams one working turn (`chatFixture.ts`): `&step=<ms>` paces it,
// `&history=<n>` puts n earlier exchanges above it, `&read=<i>` scrolls the
// log back to message i once it is drawn, as a person reading back,
// `&end=failed` ends the turn on an API error after its second message,
// `&held=<n>` ends a done turn with unsent text holding n messages,
// `&work=few|many` lists the agent's own work beside the turn (`&work-open`
// opens its line, `&work-open=end` scrolls its rows to the last),
// `&takes=never` is a computer that takes no message during a turn, so one
// sent then waits on the phone, `&draft=<text>` types text into the field
// without sending it, and `&say=<text>` types and sends text after the
// agent's first message, or after the error when the turn fails.
// `&compacted` puts two compactions before the turn, and `&summary-open`
// opens the last one's row once the turn's steps have run.
// `&attach=<n>` pastes n synthetic pictures into the field, made ready as the
// app makes them (and sent by `&say`); `&pictures=unavailable` is a computer
// that takes none; `&history-pictures` puts earlier messages with attached
// files above; `&lost=<text>` is a message with two pictures queued before
// the app closed, whose pictures were not kept.
let view: SessionView | undefined = query.get("view") === "chat" ? "chat" : undefined;
let panel: SessionPanel = query.has("paste") || view === "chat" ? "none" : "sessions";
let session = model.hubs[0].sessions[0];
const chatFixture = createChatFixture({
	stepMs: Number(query.get("step") ?? 2_500),
	history: Number(query.get("history") ?? 0),
	end: query.get("end") === "failed" ? "failed" : "done",
	held: Number(query.get("held") ?? 0),
	work: query.get("work") === "many" ? "many" : query.get("work") === "few" ? "few" : "none",
	whileWorking: query.get("takes") !== "never",
	compacted: query.has("compacted"),
	historyPictures: query.has("history-pictures"),
});
const lost = query.get("lost");
if (lost !== null) {
	const target = { terminalEpoch: "terminal-qa" };
	const entry = { kind: "queued", text: lost, target, queuedAtMs: Date.now(), pictures: 2 };
	localStorage.setItem(CHAT_QUEUE_STORAGE_KEY, JSON.stringify({ version: 1, prompts: { "session-qa": entry } }));
}
const chat = createChatView({
	queueKey: "session-qa",
	terminalEpoch: "terminal-qa",
	...chatFixture.options,
	pictures: query.get("pictures") === "unavailable" ? "unavailable" : "offered",
	// Only the scene that seeds a stored message reads storage, so no scene leaves one for the next.
	...(lost !== null ? { storage: localStorage } : {}),
	copyText: async () => true,
	openTerminal: () => {},
	fallBack: () => {},
});
const paint = () => {
	const text = `Keyboard QA — synthetic terminal\n\n❯ ${prompt}\n        clipboard target\n${transcript.dataset.notice ?? ""}`;
	const texts: string[] = [];
	const logicalLineIds: bigint[] = [];
	const rowTerminations: RowTermination[] = [];
	text.split("\n").forEach((line, index) => {
		const characters = Array.from(line);
		for (let start = 0; start < Math.max(1, characters.length); start += 42) {
			// Hmux's live viewport includes blank cells through the row's width.
			texts.push(
				characters
					.slice(start, start + 42)
					.join("")
					.padEnd(42),
			);
			logicalLineIds.push(BigInt(index + 1));
			rowTerminations.push(
				start + 42 < characters.length
					? RowTermination.SOFT_WRAP
					: RowTermination.HARD_BREAK,
			);
		}
	});
	const record = viewportFrameRecord({
		terminalEpoch: "session-qa",
		projectionRevision: ++revision,
		columns: 42,
		texts,
		logicalLineIds,
		rowTerminations,
	}).buffer as ArrayBuffer;
	if (deliver) {
		const accept = deliver;
		deliver = undefined;
		accept(record);
	} else pending = record;
	transcript.dataset.prompt = prompt;
};
function draw() {
	root.replaceChildren(
		renderSessionScreen(
			{
				machineLabel: "QA Mac",
				trail: ["Dure", "QA"],
				session,
				attached: { role: "controller" } as AttachedSession,
				panel,
				tray: TERMINAL_KEYS.filter((key) =>
					["shift-tab", "?", "/", "esc", "tab", "ctrl"].includes(key.id),
				),
				history: [],
				siblings: groups,
				viewOptions: options,
				nowMs: Date.now(),
				haptics: false,
				...(view === undefined ? {} : { view }),
			},
			{
				chat: (container) => chat.mount(container),
				switchView: (next) => {
					view = next;
					draw();
				},
				back: () => {
					location.href = "/home.html";
				},
				transcript: () => transcript,
				enableInput: () => {},
				press: (key) => {
					transcript.dataset.lastKey = key;
				},
				type: (text) => {
					prompt += text;
					paint();
				},
				paste: createTerminalPaste({
					active: () => root.isConnected,
					send: (text) => {
						prompt += text;
						paint();
					},
					stageImage: async (file) => {
						transcript.dataset.image = file.dataB64;
						transcript.dataset.imageName = file.fileName;
						return ["/tmp/clipboard-qa/pasted-image.png"];
					},
					notice: (text) => {
						transcript.dataset.notice = text;
						paint();
					},
				}),
				nativeKey: (event) => {
					if (event.key === "Backspace")
						prompt = [...prompt].slice(0, -1).join("");
					if (event.key === "Enter") prompt = "";
					paint();
				},
				draft: () => prompt,
				submit: () => {
					prompt = "";
					paint();
				},
				togglePanel: (next) => {
					panel = panel === next ? "none" : next;
					draw();
				},
				runCommand: () => {},
				openSession: (row) => {
					session = model.hubs[0].sessions.find(
						(candidate) => candidate.session_id === row.sessionId,
					)!;
					draw();
				},
				openSourceControl: () => {},
			},
		),
	);
	paint();
	chat.setVisible(view === "chat");
}
draw();
if (view === "chat") chatFixture.start((runtime) => chat.observe(runtime));
const read = query.get("read");
if (view === "chat" && read !== null) {
	const scrollBack = () => {
		const row = document.querySelectorAll<HTMLElement>(".chat__messages .chat__row")[Number(read)];
		const scroll = row?.closest<HTMLElement>(".chat__scroll");
		if (!row || !scroll) {
			setTimeout(scrollBack, 50);
			return;
		}
		scroll.scrollTop += row.getBoundingClientRect().top - scroll.getBoundingClientRect().top;
		scroll.dispatchEvent(new Event("scroll"));
	};
	scrollBack();
}
if (view === "chat" && query.has("work-open")) {
	const openWork = () => {
		const line = document.querySelector<HTMLDetailsElement>(".chat__background");
		if (!line || line.hidden) {
			setTimeout(openWork, 50);
			return;
		}
		line.open = true;
		if (query.get("work-open") !== "end") return;
		const rows = line.querySelector<HTMLElement>(".chat__background-rows");
		if (rows) rows.scrollTop = rows.scrollHeight;
	};
	openWork();
}
if (view === "chat" && query.has("summary-open")) {
	// Once the turn's steps have run, so following the newest row no longer
	// moves the log.
	setTimeout(() => {
		const rows = document.querySelectorAll<HTMLDetailsElement>("details.chat__summary");
		const row = rows[rows.length - 1];
		if (!row) return;
		row.open = true;
		row.scrollIntoView({ block: "start" });
	}, Number(query.get("step") ?? 2_500) * 8);
}
const draft = query.get("draft");
if (view === "chat" && draft !== null) {
	const input = document.querySelector<HTMLTextAreaElement>(".chat__input");
	if (input) {
		input.value = draft;
		input.dispatchEvent(new Event("input", { bubbles: true }));
	}
}
const attach = Number(query.get("attach") ?? 0);
if (view === "chat" && attach > 0) void pastePictures(attach);
const say = query.get("say");
if (view === "chat" && say !== null) {
	setTimeout(() => {
		const input = document.querySelector<HTMLTextAreaElement>(".chat__input");
		if (!input) return;
		input.value = say;
		input.dispatchEvent(new Event("input", { bubbles: true }));
		document.querySelector<HTMLButtonElement>(".chat__send")?.click();
	}, Number(query.get("step") ?? 2_500) * (query.get("end") === "failed" ? 4 : 1.5));
}

// Match the app's keyboard layout in native WebView QA, including the input pad.
document.documentElement.dataset.screen = "session";
const refit = () => {
	const viewport = window.visualViewport;
	if (!viewport) return;
	const root = document.documentElement;
	root.style.setProperty(
		"--app-viewport-height",
		`${Math.round(viewport.height)}px`,
	);
	root.style.setProperty(
		"--app-viewport-top",
		`${Math.round(viewport.offsetTop)}px`,
	);
	const covered =
		viewport.scale <= 1.01 && innerHeight - viewport.height > 120
			? innerHeight - viewport.height
			: 0;
	if (covered) root.dataset.keyboard = "on";
	else delete root.dataset.keyboard;
	publishTranscriptLift(root, {
		tray: document.querySelector(".tray"),
		drawer: document.querySelector(".tray__panel"),
		stage: document.querySelector(".session__stage"),
	});
	surface.fit();
};
refit();
window.visualViewport?.addEventListener("resize", refit);
window.visualViewport?.addEventListener("scroll", refit);
const dispose = () => {
	surface.dispose();
	window.visualViewport?.removeEventListener("resize", refit);
	window.visualViewport?.removeEventListener("scroll", refit);
};
window.addEventListener("pagehide", dispose, { once: true });
import.meta.hot?.dispose(dispose);

/** Paste `count` synthetic pictures into the chat's field, as one paste. */
async function pastePictures(count: number): Promise<void> {
	const hues = [212, 28, 148, 280, 350, 90];
	const files = await Promise.all(
		Array.from({ length: count }, (_, index) => {
			const canvas = document.createElement("canvas");
			canvas.width = index % 2 === 0 ? 1600 : 900;
			canvas.height = 1200;
			const context = canvas.getContext("2d")!;
			const hue = hues[index % hues.length];
			const fill = context.createLinearGradient(0, 0, canvas.width, canvas.height);
			fill.addColorStop(0, `hsl(${hue} 45% 62%)`);
			fill.addColorStop(1, `hsl(${hue + 40} 40% 28%)`);
			context.fillStyle = fill;
			context.fillRect(0, 0, canvas.width, canvas.height);
			context.fillStyle = "rgb(255 255 255 / 0.85)";
			context.fillRect(canvas.width * 0.12, canvas.height * 0.18, canvas.width * 0.5, canvas.height * 0.08);
			context.fillRect(canvas.width * 0.12, canvas.height * 0.34, canvas.width * 0.7, canvas.height * 0.05);
			context.fillRect(canvas.width * 0.12, canvas.height * 0.44, canvas.width * 0.6, canvas.height * 0.05);
			return new Promise<File>((resolve) =>
				canvas.toBlob((blob) => resolve(new File([blob!], `qa-${index}.png`, { type: "image/png" })), "image/png"),
			);
		}),
	);
	const input = document.querySelector<HTMLTextAreaElement>(".chat__input");
	if (!input) return;
	const paste = new Event("paste", { cancelable: true });
	Object.defineProperty(paste, "clipboardData", { value: { files, types: ["Files"] } });
	input.dispatchEvent(paste);
}
