/**
 * A conversation with one agent, for design captures (#2824): `&lang=en|ko`
 * as the other pages, and `?case=`
 * - `question` (default): an agent asks, and the person has not answered;
 * - `answered`: answers it took, one that waits for its turn and one it did
 *   not get;
 * - `long`: two days of them, with a list, code and files;
 * - `unreachable`: the computer can't be reached, and an answer was refused;
 * - `gone`: the agent was removed; `gone-away`: and its computer can't be
 *   reached;
 * - `given-back`: an answer typed on the message's notification was not sent;
 *   `given-back-unsure`: and may have arrived after all;
 * - `empty`: nothing was read yet and the computer can't be reached;
 * - `markdown`: an answer with a heading, a list, a command, a table and a
 *   link (#3014); `&picture`: and a picture with it; `&scrolled`: its table
 *   scrolled to the end.
 */
import "../src/styles.css";
import { renderAgentChatScreen } from "../src/agentChatView";
import type { PersonalOutcome } from "../src/personalCommands";
import { createTalkView } from "../src/talkView";
import { watchTextSize } from "../src/textSize";
import { applyQaLanguage } from "./language";
import { markdownAnswer, markdownQuestion } from "./messageMarkdown";

const query = new URLSearchParams(location.search);
applyQaLanguage(query);
watchTextSize();
document.documentElement.setAttribute("data-screen", "session");

const MINUTE = 60_000;
const scene = query.get("case") ?? "question";
const now = Date.now();
let seq = 0;
const said = (author: string, minutesAgo: number, body: string, more: object = {}) => {
	seq += 1;
	const createdAtMs = now - minutesAgo * MINUTE;
	return { id: `m-${seq}`, conversation: "cnv", seq, author, body, createdAtMs, ...more };
};
const agent = (minutesAgo: number, body: string, more?: object) => said("agent", minutesAgo, body, more);
const me = (minutesAgo: number, body: string, state = "taken", reason?: string) =>
	said("me", minutesAgo, body, { deliveries: [{ agent: "agent", state, reason }] });

const question = [
	me(52, "The login test fails on main since this morning. Can you look?"),
	agent(31, "Found it. The refresh token is dropped when two windows sign in at once."),
	agent(3, "Two ways to fix it:\n\n- **A** keeps the old tokens valid for a week.\n- **B** is simpler, but signs everyone out once.\n\nWhich one?"),
];
const SCENES: Record<string, () => object[]> = {
	answered: () => [
		...question,
		me(2, "B, please."),
		me(1, "And add a line to the release notes.", "held"),
		me(0, "Also tell docs-search about it.", "dropped", "inbox_full"),
	],
	long: () => [
		agent(1500, "The nightly run found 3 flaky tests. I have a fix for two of them.", {
			attachments: [{ id: "a", name: "flaky-tests.csv", mediaType: "text/csv", bytes: 900 }],
		}),
		me(1490, "Fix all three before the release."),
		...question,
		me(2, "B, please."),
		agent(1, "Done. This is the whole change:\n\n```\nexpect(session.tokens).toHaveLength(1);\n```\n\nThe test now signs in from two windows at once.", {
			attachments: [
				{ id: "b", name: "before.png", mediaType: "image/png", bytes: 9 },
				{ id: "c", name: "after.png", mediaType: "image/png", bytes: 9 },
			],
		}),
	],
	empty: () => [],
	markdown: () => [
		me(4, markdownQuestion()),
		agent(1, markdownAnswer(), query.has("picture")
			? { attachments: [{ id: "p", name: "login-suite.png", mediaType: "image/png", bytes: 9 }] }
			: {}),
	],
};
const messages = (SCENES[scene] ?? (() => question))();
const gone = scene.startsWith("gone");
const away = ["unreachable", "gone-away", "empty"].includes(scene);
const answer = { answer: "messages", with: { messages, more: scene === "long" } };
/** What the failed answer's notice puts into the field. */
const givenBack = scene.startsWith("given-back") ? "B, please. And add a line to the release notes." : undefined;
const draft = givenBack && {
	text: givenBack,
	...(scene === "given-back-unsure" ? { answer: { text: givenBack, clientId: "alert-4" } } : {}),
};
const reached = async (outcome: PersonalOutcome) => {
	if (away) throw new Error("away");
	return outcome;
};

const view = createTalkView({
	row: {
		conversation: "cnv",
		kind: "dm",
		with: [{ principal: "agent", kind: "agent", agentId: "agent-login", name: "login-fix", ...(gone ? { here: false } : {}) }],
		newest: { seq, atMs: now, author: "agent", text: "", files: 0 },
		unread: 1,
		asking: 0,
		lastReadSeq: scene === "question" || scene === "unreachable" ? 2 : seq,
	},
	computer: "MacBook Pro",
	query: () => reached({ result: { answer } }),
	command: () => reached({ result: { reply: { reply: "done" } } }),
	...(away && scene !== "empty" ? { kept: { readAtMs: now - 95 * MINUTE, answer } } : {}),
	keep: () => {},
	draft: { read: () => draft || undefined, write: () => {} },
	copyText: async () => true,
	openLink: () => {},
});
document.getElementById("root")!.append(
	renderAgentChatScreen(
		{ title: "login-fix", machine: "dure · MacBook Pro" },
		{ back: () => {}, chat: (container) => view.mount(container), ...(gone ? {} : { work: () => {} }) },
	),
);
view.setVisible(true);
if (query.has("scrolled")) {
	// Once the answer is drawn.
	setTimeout(() => {
		const table = document.querySelector(".chat__table");
		if (table) table.scrollLeft = table.scrollWidth;
	}, 900);
}
if (scene === "unreachable") {
	const input = document.querySelector<HTMLTextAreaElement>(".chat__input")!;
	input.value = "B, please.";
	input.dispatchEvent(new Event("input"));
	document.querySelector<HTMLButtonElement>(".chat__send")!.click();
}
