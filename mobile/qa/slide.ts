/** The whole app over the demo transport, with one conversation that holds
 * pictures and a wide table, for `work-slide.mjs`. */
import "../src/styles.css";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import { base64ToBytes } from "@/lib/platform/base64";
import { sha256Hex } from "@/lib/platform/sha256";
import { startApp } from "../src/app";
import { STUDIO_HUB_ID } from "../src/demo/demoData";
import { ipc } from "../src/ipc";
import { type PersonalQuery, personalCommands } from "../src/personalCommands";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "../src/settingsPreferences";
import { markdownAnswer, markdownQuestion } from "./messageMarkdown";
import { picturePng } from "./pictures";

if (import.meta.env.VITE_DURE_DEMO !== "1") throw new Error("Slide QA requires the demo transport");
saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "en", haptics: false });

const AGENT = "prn-login-fix";
const now = Date.now();
const pictures = await Promise.all([0, 1, 2].map(async (index) => {
	const data = picturePng(index, 900, 640);
	const bytes = base64ToBytes(data);
	return { data, file: { id: `f-${index}`, name: `screen-${index}.png`, mediaType: "image/png", bytes: bytes.length, sha256: await sha256Hex(bytes) } };
}));
const messages = Array.from({ length: 12 }, (_, index) => ({
	id: `m-${index + 1}`,
	conversation: "cnv-slide",
	seq: index + 1,
	author: index % 2 ? AGENT : "me",
	body: index % 2 ? markdownAnswer() : markdownQuestion(),
	createdAtMs: now - (12 - index) * 60_000,
	...(index % 4 === 1 ? { attachments: [pictures[(index >> 2) % 3].file] } : {}),
}));
const recent: TeamRecentConversation = {
	conversation: "cnv-slide",
	kind: "dm",
	with: [{ principal: AGENT, kind: "agent", agentId: "login-fix", name: "login-fix" }],
	newest: { seq: 12, atMs: now - 60_000, author: AGENT, text: "Sign-in fixed", files: 0 },
	unread: 0,
	asking: 0,
	lastReadSeq: 12,
};

// One computer that always answers the same, so only the slide changes a frame.
const original = { ...ipc };
ipc.hubList = async () => (await original.hubList()).filter(({ id }) => id === STUDIO_HUB_ID);
const probe = original.hubOpen(STUDIO_HUB_ID);
ipc.hubOpen = async () => ({ ...(await probe), personal: true });
ipc.listServers = async () => ({ version: 0, servers: [] });

personalCommands.hubPersonalQuery = async (_place: string, query: PersonalQuery) => {
	if (query.read === "file") {
		const picture = pictures.find(({ file }) => file.id === query.attachment)!;
		return { result: { file: picture.file, data: picture.data, more: false } };
	}
	if (query.read === "timeline") return { result: { answer: { answer: "messages", with: { messages, more: false } } } };
	return { result: { answer: { answer: "recent", with: { organizationId: "org-1", items: [recent] } } } };
};
personalCommands.hubPersonalCommand = async () => ({ result: { reply: { reply: "done" } } });

const dispose = startApp(document.querySelector<HTMLElement>("#root")!);
window.addEventListener("pagehide", dispose, { once: true });
