/**
 * A conversation with one agent, for design captures (#2824): `&lang=en|ko`
 * as the other pages, and `?case=`
 * - `question` (default): an agent asks, and the person has not answered;
 * - `working`: a ten-minute turn, with its program's words when `&report` is set;
 *   `&ahead` starts it now on a computer ten minutes behind the phone;
 * - `no-output`: a quiet turn with a terminal the phone can open;
 * - `answered`: the person's answers after the question;
 * - `long`: two days of them, with a list, code and files;
 * - `files`: pictures and other files, from both; `files-opening`: one is being
 *   read; `files-failed`: each reason why one did not open; `text-files`: a
 *   long Markdown note, a code file and a log over 64 KB, as their first
 *   lines, under a message with emphasis and a link (#3114);
 * - `versions`: a picture sent three times as newer versions of one (#4573),
 *   the earlier two folded; `versions-open`: and opened; `versions-answered`:
 *   one the person answered, which stays; `versions-older`: the first is on a
 *   page not read yet;
 * - `markdown`: an answer with a heading, a list, a command, a table and a
 *   link (#3014); `&picture`: and a picture and a file with it; `&scrolled`:
 *   its table scrolled to the end;
 * - `unreachable`: the computer can't be reached, and an answer was refused;
 * - `gone`: the agent was removed; `gone-away`: and its computer can't be
 *   reached;
 * - `given-back`: an answer typed on the message's notification was not sent;
 *   `given-back-unsure`: and may have arrived after all;
 * - `attach`: files wait in the field with an answer; `attach-many`: as many as
 *   go; `sending`: they are on their way; `attach-refused`: the computer is too
 *   old to take them; `attach-lost`: the app ended before they were sent;
 * - `delivery`: messages waiting for a step, approval, question or unknown reason;
 * - `waiting`, `waiting-two`: the agent's terminal has not taken one or two messages;
 * - `unconfirmed`: a message whose arrival is unknown, with a manual way to send again;
 * - `missed`: a message its agent never got, with Send again under the longest
 *   reason (#4416); `missed-again`: after a tap; `missed-refused`: the computer
 *   didn't take it;
 * - `empty`: nothing was read yet and the computer can't be reached.
 * - `account`: a new agent whose account Dure chose, with a long name for `&long`;
 * - `receipts`: answered, read and sent messages beside a delivery wait;
 * - `asks-approval`: the agent asks for an approval the phone answers, above
 *   the box (#3113); `asks-terminal`: one only its terminal answers;
 *   `asks-question`: it waits for the person's answer; `asks-options`: a one-choice
 *   question the phone answers (#2011); `asks-resume`: how to resume a long conversation;
 *   `asks-answered`: its computer took the answer and the agent works again.
 * - `asks-failed`: the agent's last turn failed (#4290) on a lost connection,
 *   which the phone can send again; `asks-failed-refused`: that did not go;
 *   `asks-failed-signin`: on a sign-in; `asks-failed-limit`: on a usage
 *   limit, with the account switch the computer offers, which resets in
 *   `&limit=<minutes>`; `asks-failed-cloud`: in Codex Cloud,
 *   with its sentence; `asks-failed-unknown`: for a reason nobody knows;
 *   `asks-failed-resting`: the agent rests since; `asks-failed-terminal`: a
 *   terminal agent's, which `&limit=<minutes>` stops at its limit;
 *   `asks-failed-model`: on the limit of a group of models,
 *   with the model its computer offers (#4621), `&name=` for another name;
 *   `asks-failed-model-moving`: while it changes; `asks-failed-model-failed`,
 *   `asks-failed-model-untold`: after a press that came to that.
 *   `asks-failed-model-waits`, `-input`, `-byhand`: the change waits for
 *   background work or typed text, or the person tells the agent then.
 * - `go-on-untold`: it runs another model after a limit and wasn't told to go
 *   on (#4621).
 * - `goes-on`: it goes on by itself after a passing fault (#4529);
 *   `goes-on-unreached`: once its provider answers; `goes-on-unknown`: for a
 *   cause its computer doesn't know. With `&choice` its computer takes the
 *   two choices; `&choice=sending|goes_on|over|unavailable|not_reached`: after a press.
 * - `cloud-changes`: the changes of its last turn are still in the cloud
 *   (#4429). `&seen=public|internal|unknown`: who would see the branch;
 * - `suggestions`, `suggestions-long`: two or six replies under an ordinary
 *   message. `suggestions-sent` and `suggestions-refused` tap the first.
 * - questions with choices or fields under the agent's message
 *   (`talkQuestion.ts`): `choice`, one of two, tapped at once; `choice-several`,
 *   two of three chosen, with Send; `fields`, one filled in; `chosen` and
 *   `filled`, as the computer settled them; `choice-update`, a computer too old
 *   to take them; `choice-server`, a server's; `choice-refused`, one refused
 *   whole, with what was chosen kept; `withdrawn`, which the agent took back;
 * - `secret`: an agent's command asks for a password, key or code, which is
 *   given on the computer (#3487); `secret-long`, one with a long name;
 *   `secret-widest`, one whose name is wider than a small phone;
 *   `secret-given` and `secret-declined`, after the reply. `secret-open`, `secret-refused`,
 *   `secret-unknown` and `secret-held` use a directly paired holder.
 *
 * `&works` has the agent work now.
 */
import "../src/styles.css";
import "./device.css";
import { renderAgentChatScreen } from "../src/agentChatView";
import { bytesToBase64, base64ToBytes } from "@/lib/platform/base64";
import { sha256Hex } from "@/lib/platform/sha256";
import type { ComposerItem } from "../src/composerPictures";
import type { AgentChatTimeline } from "../src/agentChatTimelineWire";
import { createApprovalGate } from "../src/approvalGate";
import type { FaultChoiceState } from "../src/faultChoices";
import { createHomeChatRequests } from "../src/homeChatRequests";
import { homeRows, openRequests } from "../src/homeProjection";
import { t } from "../src/i18n";
import { createModelOfferPresses } from "../src/modelOfferPresses";
import type { PersonalCommand, PersonalOutcome, PersonalQuery } from "../src/personalCommands";
import { turnClock } from "../src/computerClock";
import { createTalkView } from "../src/talkView";
import { talkAgentRow, talkAskCard } from "../src/talkAsk";
import { createTalkCloud } from "../src/talkCloud";
import { createUnfinishedChoices } from "../src/unfinishedChoices";
import type { HubProbeSession } from "../src/ipc";
import { type RecentListRow, recentKey } from "@/lib/team/recentConversations";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import type { HubModelChangeWait, HubModelOffer } from "@/lib/hub/agentSettingWire";
import { watchTextSize } from "../src/textSize";
import { applyQaLanguage } from "./language";
import { suggestedRepliesFixture } from "./talkFixture";
import { fixtureText } from "@/qa/teamChannelsTexts";
import { markdownAnswer, markdownQuestion } from "./messageMarkdown";
import { picturePng } from "./pictures";

const query = new URLSearchParams(location.search);
applyQaLanguage(query);
watchTextSize();
if (query.has("light")) document.documentElement.classList.add("qa-light");
document.documentElement.setAttribute("data-screen", "session");

const MINUTE = 60_000;
const scene = query.get("case") ?? "question";
/** Where the conversation is, by scene: a server's, or a computer's own. */
const places: Record<string, string> = {
	server: "build-01",
	"choice-server": "build-01",
	receipts: "Work computer",
	delivery: "Laptop",
	"limit-menu": "Laptop",
	unconfirmed: "Laptop",
	"secret-long": "design-studio-mac-mini-second-floor",
	"secret-widest": "design-studio-mac-mini-second-floor-meeting-room-by-the-window",
};
const paired = ["secret-open", "secret-refused", "secret-unknown", "secret-held", "secret-sent", "secret-until", "secret-expired", "secret-stopped"].includes(scene);
const computer = paired ? "Work computer" : places[scene] ?? "MacBook Pro";
const waiting = scene === "waiting" || scene === "waiting-two" || scene === "limit-menu";
const agentName = scene === "waiting-two" ? "login-session-renewal-integration-tests" : scene === "receipts" ? "phone-layout" : "login-fix";
const ahead = scene === "working" && query.has("ahead");
const now = Date.now() - (ahead ? 10 * MINUTE : 0);
let seq = 0;
const said = (author: string, minutesAgo: number, body: string, more: object = {}) => {
	seq += 1;
	const createdAtMs = now - minutesAgo * MINUTE;
	return { id: `m-${seq}`, conversation: "cnv", seq, author, body, createdAtMs, ...more };
};
const agent = (minutesAgo: number, body: string, more?: object) => said("agent", minutesAgo, body, more);
const me = (minutesAgo: number, body: string, attachments?: object[]) =>
	said("me", minutesAgo, body, attachments ? { attachments } : {});
const held = (minutesAgo: number, body: string) =>
	said("me", minutesAgo, body, { notDelivered: [{ agent: "agent", limit: "delivery.waiting" }] });

/** The files the computer keeps, by their id. */
const kept = new Map<string, Uint8Array<ArrayBuffer>>();
const file = async (name: string, mediaType: string, bytes: Uint8Array<ArrayBuffer>) => {
	const id = `att-${kept.size}`;
	kept.set(id, bytes);
	return { id, name, mediaType, bytes: bytes.length, sha256: await sha256Hex(bytes) };
};
const shot = (index: number, name: string, width: number, height: number) =>
	file(name, "image/png", base64ToBytes(picturePng(index, width, height)));
/** A text file with real lines, as the backend marks one. */
const text = (name: string) => file(name, "text/plain", new TextEncoder().encode(fixtureText(name) ?? ""));
/** Of the types a backend finds by the bytes. */
const other = (name: string, mediaType: "application/pdf" | "text/plain" | "application/octet-stream", size: number) =>
	file(name, mediaType, new Uint8Array(size));

const question = [
	me(52, "The login test fails on main since this morning. Can you look?"),
	agent(31, "Found it. The refresh token is dropped when two windows sign in at once."),
	agent(3, "Two ways to fix it:\n\n- **A** keeps the old tokens valid for a week.\n- **B** is simpler, but signs everyone out once.\n\nWhich one?"),
];
/** The choices and fields the agent's question asks with. */
const CHOICES = [
	{ id: "a", label: "A: keep the old tokens valid for a week" },
	{ id: "b", label: "B: sign everyone out once" },
	{ id: "c", label: "Also clear the stale sessions table" },
];
const choices = (most: number) => ({
	kind: "select",
	options: CHOICES.slice(0, most + 1),
	minSelections: 1,
	maxSelections: most,
});
const form = {
	kind: "fields",
	fields: [
		{ id: "branch", label: "Which branch do I fix it on?", value: "main" },
		{ id: "when", label: "When may I sign people out?" },
	],
};
/** The conversation up to the agent's question, in the state given. */
const posing = (response: object, state = "open", more: object = {}) => [
	me(52, "The login test fails on main since this morning. Can you look?"),
	agent(31, "Found it. The refresh token is dropped when two windows sign in at once."),
	agent(3, "Two ways to fix it. Which one?", { ask: { response, state, ...more } }),
];
/** The question answered with `value`, in the person's message after it. */
const settledAs = (response: object, words: string, value: object) => {
	const asked = posing(response, "answered", { settledBy: seq + 4 });
	return [...asked, said("me", 1, words, { answers: { seq, value } })];
};
/** An agent's command that asks for a secret, as its computer tells a phone. */
const secret = (state: "open" | "answered") => [
	me(52, "Publish the package when the checks pass."),
	agent(3, "Asks for a password, key or code for one command. Give it in Dure's Work screen on this computer.", {
		ask: { response: { kind: "secret" }, state },
	}),
];
const secretReply = (given: boolean) => [
	...secret("answered"),
	said("me", 1, given ? "npm token: given, once" : "npm token: not given", { answers: { seq, value: { kind: "secret", given } } }),
];
const ASKED: Record<string, () => object[]> = {
	secret: () => secret("open"),
	"secret-open": () => secret("open"),
	"secret-refused": () => secret("open"),
	"secret-unknown": () => secret("open"),
	"secret-held": () => secret("answered"),
	"secret-expired": () => secret("answered"),
	"secret-stopped": () => secret("answered"),
	"secret-until": () => ASKED["secret-sent"](),
	"secret-sent": () => [
		agent(4, "The release notes are ready."),
		said("me", 2, "Sent for the release.", { clientId: "offer-" + "a".repeat(32) }),
	],
	"secret-long": () => secret("open"),
	"secret-widest": () => secret("open"),
	"secret-given": () => secretReply(true),
	"secret-declined": () => secretReply(false),
	choice: () => posing(choices(1)),
	"choice-several": () => posing(choices(2)),
	fields: () => posing(form),
	"choice-update": () => posing(choices(1)),
	"choice-server": () => posing(choices(1)),
	"choice-refused": () => posing(choices(1)),
	withdrawn: () => posing(choices(1), "withdrawn"),
	chosen: () => settledAs(choices(1), "B: sign everyone out once", { kind: "select", optionIds: ["b"] }),
	filled: () =>
		settledAs(form, "Which branch do I fix it on?: release/0.3\nWhen may I sign people out?: after 18:00", {
			kind: "fields",
			values: [{ id: "branch", value: "release/0.3" }, { id: "when", value: "after 18:00" }],
		}),
};
/** One picture sent three times, each with what changed: all three in a row,
 * and with the person's words after the first. */
const versions = async () => {
	/** The number of the first version, after the person's request. */
	const first = seq + 2;
	const send = async (minutesAgo: number, words: string, index: number, more: object = {}) =>
		agent(minutesAgo, words, { attachments: [await shot(index, "pricing.png", 1200, 800)], ...more });
	if (scene === "versions-answered") {
		const answered = [
			me(52, "Send me a picture of the new pricing page."),
			await send(31, "A first draft.", 0, { replacedBy: first + 2 }),
			me(28, "Make the middle plan stand out more."),
			await send(24, "The middle plan stands out now.", 1, { replaces: { first } }),
		];
		return { folded: [], answered };
	}
	const folded = [
		me(52, "Send me a picture of the new pricing page."),
		await send(31, "A first draft.", 0, { replacedBy: first + 1 }),
		await send(24, "The middle plan stands out now.", 1, { replaces: { first }, replacedBy: first + 2 }),
		await send(13, "Added yearly prices and lined up the buttons.", 2, { replaces: { first } }),
	];
	return { folded, answered: [] };
};
const suggestions = () => {
	const korean = document.documentElement.lang === "ko";
	const { body, choices } = suggestedRepliesFixture(scene === "suggestions-long", korean);
	return [
		me(14, korean ? "두 창에서 동시에 로그인하면 오류가 나요. 확인해 주세요." : "Login fails with two windows open. Can you take a look?"),
		agent(2, body, { choices }),
	];
};
const SCENES: Record<string, () => object[] | Promise<object[]>> = {
	"asks-resume": () => {
		const korean = document.documentElement.lang === "ko";
		return [
			me(20, korean ? "두 창에서 동시에 로그인하면 오류가 나요. 확인해 주세요." : "Login fails with two windows open. Can you take a look?"),
			agent(3, korean ? "오류를 재현했습니다. 두 창이 동시에 토큰을 갱신하는지 확인하고 있습니다." : "I reproduced the error. I'm checking whether both windows refresh the token at once."),
		];
	},
	suggestions,
	"suggestions-long": suggestions,
	"suggestions-sent": suggestions,
	"suggestions-refused": suggestions,
	"cloud-changes": () => [
		me(14, "Fix the login test that fails now and then."),
		agent(2, "The test waited for a fixed time. It now waits for the page.\n\nChanges not pushed."),
	],
	working: () => [
		me(14, "What changed in the sign-in flow?"),
		agent(12, "A second window can now use the same session."),
		me(ahead ? 0 : 10, "Please run the tests for both windows."),
	],
	"no-output": () => [me(85, "Please run the workspace tests."), agent(83, "Starting the test suite now.")],
	"heavy-turn": () => [
		me(8, "Please run the workspace tests."),
		agent(6, "Starting the test suite now."),
	],
	...ASKED,
	waiting: () => [held(2, "Can you check why the login test fails on main?")],
	"waiting-two": () => [
		held(3, "Can you check why the login test fails on main?"),
		held(1, "Try signing in from two windows at once."),
	],
	account: () => [me(1, "Describe the changes since the last release."), agent(0, "I am reading them.")],
	receipts: () => [
		me(8, "Please check the phone layout."),
		me(7, "Use the narrow screen too."),
		agent(5, "Both sizes fit. The change is ready."),
		me(3, "Please check the dark theme."),
		{ ...me(0, "And include the Korean screen."), notDelivered: [{ agent: "agent", limit: "agent.step" }] },
	],
	unconfirmed: () => [
		agent(4, "I am checking the build."),
		said("me", 1, "Please check the phone layout too.", {
			notDelivered: [{ agent: "agent", limit: "delivery.unconfirmed" }],
		}),
	],
	"limit-menu": () => [
		agent(6, "Hit the usage limit while checking the build."),
		said("me", 1, "Please finish the checks once the limit resets.", {
			notDelivered: [{ agent: "agent", limit: "delivery.limit_menu", untilMs: now + 90 * MINUTE }],
		}),
	],
	missed: () => [
		agent(9, "I am checking the build."),
		said("me", 4, "Please check the phone layout too, on the smallest screen.", {
			clientId: "first",
			notDelivered: [{ agent: "agent", limit: "delivery.person_prompt" }],
		}),
	],
	"missed-again": () => SCENES.missed(),
	"missed-refused": () => SCENES.missed(),
	delivery: () => [
		agent(4, "I am running the checks."),
		...["step", "approval", "question", "future"].map((reason, index) =>
			said("me", 3 - index, ["Check the phone layout too.", "Keep the current settings.", "Use the smaller option.", "Send the result here."][index], {
				notDelivered: [{ agent: "agent", limit: `agent.${reason}` }],
			}),
		),
	],
	answered: () => [
		...question,
		me(2, "B, please."),
		me(1, "And add a line to the release notes."),
		me(0, "Also tell docs-search about it."),
	],
	reply: () => [
		me(52, "Check both the migration and the lint failure."),
		agent(14, "Migration is ready on branch fix/auth-refresh."),
		agent(14, "Lint is green after fixing the unused import."),
	],
	"reply-sent": () => {
		const asked = me(52, "Check both the migration and the lint failure.");
		const first = agent(14, "Migration is ready on branch fix/auth-refresh.");
		const second = agent(14, "Lint is green after fixing the unused import.");
		return [
			asked,
			first,
			second,
			said("me", 2, "Ship that one first.", { answers: { seq: first.seq } }),
			agent(1, "Starting the migration deploy now."),
		];
	},
	"reply-many": () => {
		const asked = me(48, "Please triage all four items from the release checklist.");
		const item1 = agent(40, "1. Auth token rotation passes all integration tests.");
		const item2 = agent(35, "2. Push notification badge count resets on read.");
		const item3 = agent(30, "3. Build script skips macOS signing in local dry runs.");
		const item4 = agent(
			25,
			"4. Release notes draft is ready in docs/releases/v0.3.92.md for a very long review cycle with several stakeholders.",
		);
		return [
			asked,
			item1,
			item2,
			item3,
			item4,
			said("me", 18, "Good, merge #1 right away.", { answers: { seq: item1.seq } }),
			said("me", 10, "Hold #3 until the release tag is cut.", { answers: { seq: item3.seq } }),
			agent(4, "Merged #1 and holding #3."),
		];
	},
	"reply-update": () => SCENES.reply(),
	"reply-not-allowed": () => SCENES.reply(),
	files: async () => [
		me(52, "The sign-in button sits too low on small phones.", [await shot(0, "sign-in.png", 390, 844)]),
		agent(31, "Fixed. Before and after, and the numbers for every size I checked:", {
			attachments: [
				await shot(1, "before.png", 1200, 800),
				await shot(2, "after.png", 1200, 800),
				await other("sizes.csv", "text/plain", 4_300),
				await other("release-checklist-for-the-sign-in-change.pdf", "application/pdf", 1_240_000),
			],
		}),
		me(4, "Can I see it move?"),
		agent(3, "Here.", { attachments: [await other("sign-in.mp4", "application/octet-stream", 5 * 1024 * 1024)] }),
	],
	versions: async () => (await versions()).folded,
	"versions-open": async () => (await versions()).folded,
	"versions-answered": async () => (await versions()).answered,
	"versions-older": async () => {
		const first = seq + 2;
		const steps = (from: number, count: number) =>
			Array.from({ length: count }, (_, index) => agent(from - index, `Checked page ${from - index} of the site.`));
		return [
			me(60, "Send me a picture of the new pricing page."),
			agent(59, "A first draft.", { attachments: [await shot(0, "pricing.png", 1200, 800)], replacedBy: first + 21 }),
			...steps(58, 20),
			agent(30, "The middle plan stands out now.", { attachments: [await shot(1, "pricing.png", 1200, 800)], replaces: { first }, replacedBy: first + 26 }),
			...steps(29, 4),
			agent(20, "Added yearly prices.", { attachments: [await shot(2, "pricing.png", 1200, 800)], replaces: { first } }),
			...steps(19, 8),
		];
	},
	"files-failed": async () => [
		agent(31, "The report, the build log and the whole trace:", {
			attachments: [
				await other("report.pdf", "application/pdf", 1_240_000),
				await other("build.log", "text/plain", 88_000),
				await other("trace.perfetto", "application/octet-stream", 9_000_000),
				await other("notes.md", "text/plain", 2_100),
				await other("summary.csv", "text/plain", 900),
				await shot(2, "after.png", 1200, 800),
			],
		}),
	],
	"text-files": async () => [
		me(40, "Can you write down how fixtures are named?"),
		agent(31, "The rules, the renderer and _today's_ build log, as [the policy](https://example.com/policy) asks:", {
			attachments: [await text("message-rules.md"), await text("renderMessage.ts"), await text("build.log")],
		}),
	],
	long: async () => [
		agent(1500, "The nightly run found 3 flaky tests. I have a fix for two of them.", {
			attachments: [await other("flaky-tests.csv", "text/plain", 900)],
		}),
		me(1490, "Fix all three before the release."),
		...question,
		me(2, "B, please."),
		agent(1, "Done. This is the whole change:\n\n```\nexpect(session.tokens).toHaveLength(1);\n```\n\nThe test now signs in from two windows at once.", {
			attachments: [
				await shot(1, "before.png", 1200, 800),
				await shot(2, "after.png", 1200, 800),
			],
		}),
	],
	empty: () => [],
	markdown: async () => [
		me(4, markdownQuestion()),
		agent(1, markdownAnswer(), query.has("picture")
			? {
					attachments: [
						await shot(1, "login-suite.png", 1200, 800),
						await other("login-suite.log", "text/plain", 12_000),
					],
				}
			: {}),
	],
};
const messages = await (SCENES[scene === "files-opening" ? "files" : scene] ?? (() => question))();
const gone = scene.startsWith("gone");
const away = ["unreachable", "gone-away", "empty"].includes(scene);
const answer = { answer: "messages", with: { messages, more: scene === "long", ...(scene === "receipts" ? {
	receipts: [
		{ seq: 4, status: "answered" }, { seq: 5, status: "answered" },
		{ seq: 7, status: "read" }, { seq: 8, status: "sent" },
	],
} : {}) } };
/** What the failed answer's notice puts into the field. */
const givenBack = scene.startsWith("given-back") ? "B, please. And add a line to the release notes." : undefined;
const pictureItem = (index: number, name: string, width: number, height: number): ComposerItem => {
	const id = `item-${name}`;
	return { id, name, picture: { id, mediaType: "image/png", dataB64: picturePng(index, width, height) } };
};
const fileItem = (name: string, bytes: number): ComposerItem => ({
	id: `item-${name}`,
	name,
	file: new Blob([new Uint8Array(bytes)]),
});
const attached = [
	pictureItem(0, "sign-in.png", 390, 844),
	fileItem("release-checklist-for-the-sign-in-change.pdf", 5 * 1024 * 1024),
];
const ITEMS: Record<string, readonly ComposerItem[]> = {
	attach: attached,
	reply: [attached[0]],
	sending: attached,
	"attach-refused": attached,
	"attach-many": [
		...attached,
		pictureItem(1, "before.png", 1200, 800),
		pictureItem(2, "after.png", 1200, 800),
		...["a.csv", "build.log", "notes.md", "trace.perfetto", "plan.pdf", "sizes.csv"].map((name) => fileItem(name, 900)),
	],
};
const items = ITEMS[scene];
const filesLost = scene === "attach-lost";
const seqAt = (index: number) => (messages[index] as { seq?: number } | undefined)?.seq;
const replyDraft =
	scene === "reply" || scene === "reply-update" || scene === "reply-not-allowed"
		? seqAt(1)
		: scene === "reply-many"
			? seqAt(4)
			: undefined;
const left =
	givenBack ??
	(scene === "reply"
		? "Ship that one first."
		: scene === "reply-many"
			? "Looks good — add the mobile screenshot note."
			: scene === "reply-update" || scene === "reply-not-allowed"
				? "Ship that one first."
				: (items || filesLost) && "B, please. This is how it should look.");
const draft = (left || replyDraft !== undefined) && {
	text: left || "",
	...(replyDraft !== undefined ? { replyTo: replyDraft } : {}),
	...(items ? { items } : {}),
	...(filesLost ? { filesLost: ["item-sign-in.png"] } : {}),
	...(scene === "given-back-unsure" ? { answer: { text: left || "", clientId: "alert-4" } } : {}),
};
const reached = async (outcome: PersonalOutcome) => {
	if (away) throw new Error("away");
	return outcome;
};

/** What the computer answers for a file: in `files-opening` the first part of a
 * large one and then nothing, in `files-failed` one reason after another. */
const FAILURES = [
	{ failed: "unavailable" },
	{ failed: "invalid_request" },
	undefined,
	{ result: { refused: { refused: "not_found" } } },
	{ result: { refused: { refused: "denied" } } },
	{ failed: "invalid_request" },
] as const;
const fileAnswer = (asked: Extract<PersonalQuery, { read: "file" }>): Promise<PersonalOutcome> => {
	const bytes = kept.get(asked.attachment)!;
	const failed = scene === "files-failed" ? FAILURES[Number(asked.attachment.slice("att-".length))] : undefined;
	if (failed) return reached(failed);
	if (scene === "files-opening" && asked.offset > 0) return new Promise(() => {});
	const part = bytes.subarray(asked.offset, asked.offset + asked.limit);
	const carried = messages.flatMap((each) => (each as { attachments?: { id: string }[] }).attachments ?? []);
	return reached({
		result: {
			file: carried.find(({ id }) => id === asked.attachment),
			data: bytesToBase64(part),
			more: asked.offset + part.length < bytes.length,
		},
	});
};

/** What the computer answers for a file it is sent: in `sending` the large one
 * stays on its way after two parts (`halted`). */
let halted = false;
const command = (asked: PersonalCommand): Promise<PersonalOutcome> => {
	if (scene === "attach-refused" || scene === "reply-update") return reached({ failed: "invalid_request" });
	if (scene === "reply-not-allowed") return reached({ failed: "phone_not_allowed" });
	if (asked.do === "post" && asked.answers) {
		if (scene === "suggestions-refused") return reached({ failed: "invalid_request" });
		if (scene.startsWith("suggestions")) {
			messages.push(said("me", 0, asked.body, { clientId: asked.clientId, answers: asked.answers }));
			return reached({ result: { reply: { reply: "posted", seq } } });
		}
		return reached(scene === "choice-refused" ? { failed: "invalid_request" } : { result: { reply: { reply: "posted", seq: 4 } } });
	}
	if (scene === "missed-refused" && asked.do === "post") return reached({ failed: "unavailable" });
	if (scene === "missed-again" && asked.do === "post")
		messages.push(said("me", 0, asked.body, { clientId: asked.clientId }));
	if (asked.do === "upload_begin") return reached({ result: { upload: asked.name } });
	if (asked.do === "upload_end") return reached({ result: { reply: { reply: "uploaded", attachment: asked.upload } } });
	if (asked.do !== "upload_part") return reached({ result: { reply: { reply: "done" } } });
	if (asked.offset >= 2 * 1024 * 1024) {
		halted = true;
		return new Promise(() => {});
	}
	return reached({ result: { received: asked.offset + base64ToBytes(asked.data).length } });
};

const row: TeamRecentConversation = {
	conversation: "cnv",
	kind: "dm",
	with: [{ principal: "agent", kind: "agent", agentId: "agent-login", name: agentName, ...(gone ? { here: false } : {}) }],
	newest: { seq, atMs: now, author: "agent", text: "", files: 0 },
	unread: 1,
	asking: 0,
	lastReadSeq: scene === "question" || scene === "unreachable" ? 2 : seq,
};

/** The agent as its computer lists it in the `asks-` scenes: in which state,
 * and whether the computer takes its approval's answer from the phone. */
const ASKING: Record<string, readonly [string, boolean]> = {
	"asks-approval": ["blocked", true],
	"asks-terminal": ["blocked", false],
	"asks-question": ["input", true],
	"asks-options": ["input", true],
	"asks-resume": ["input", true],
	"asks-answered": ["working", true],
	"asks-failed": ["error", true],
	"asks-failed-refused": ["error", true],
	"asks-failed-signin": ["error", true],
	"asks-failed-limit": ["error", true],
	"asks-failed-cloud": ["error", true],
	"asks-failed-unknown": ["error", true],
	"asks-failed-resting": ["error", true],
	"asks-failed-terminal": ["error", true],
	"asks-failed-terminal-limit": ["error", true],
	"asks-failed-model": ["error", true],
	"asks-failed-model-moving": ["error", true],
	"asks-failed-model-failed": ["error", true],
	"asks-failed-model-untold": ["error", true],
	"asks-failed-model-waits": ["error", true],
	"asks-failed-model-waits-input": ["error", true],
	"asks-failed-model-waits-byhand": ["error", true],
	"continues-model": ["waiting", true],
	"continues-model-waits": ["waiting", true],
	"goes-on": ["waiting", true],
	"goes-on-unreached": ["waiting", true],
	"goes-on-unknown": ["waiting", true],
	"cloud-changes": ["waiting", true],
	"go-on-untold": ["waiting", true],
	"unfinished": ["exited", true],
	"unfinished-ended": ["exited", true],
};
/** The model the computer offers in the `asks-failed-model` scenes, and in
 * `continues-model` to an agent that goes on by itself after the reset. */
const modelOffer: HubModelOffer | undefined = /^(asks-failed|continues)-model(?!-waits)/.test(scene) ? {
	group: "Claude and GPT models", stop: "4", model: "gemini-4-neon", name: query.get("name") ?? "Gemini 4 Neon",
	...(scene.endsWith("-moving") ? { moving: true } : {}),
	...(scene.endsWith("-failed") ? { failed: "unchanged" } : {}),
	...(scene.endsWith("-untold") ? { failed: "untold" } : {}),
} : undefined;
/** The change of model that waits in the `-model-waits` scenes. */
const modelWait: HubModelChangeWait | undefined = /^(asks-failed|continues)-model-waits/.test(scene) ? {
	group: "Claude and GPT models", name: query.get("name") ?? "Gemini 4 Neon",
	after: scene.endsWith("-input") ? "input" : "work",
	...(scene.endsWith("-byhand") ? {} : { told: true }),
} : undefined;
const LIMITED = { reason: "usage_limit", words: "Individual quota reached." };
/** How the turn of each `asks-failed` scene ended, as its timeline says. */
const FAILED: Record<string, { readonly reason: string; readonly error?: string; readonly code?: string; readonly words: string }> = {
	"asks-failed": { reason: "provider_error", error: "server_error", words: "socket hang up" },
	"asks-failed-refused": { reason: "provider_error", error: "server_error", words: "socket hang up" },
	"asks-failed-signin": { reason: "authentication_failed", error: "authentication_failed", words: "API Error: 401" },
	"asks-failed-limit": { reason: "usage_limit", words: "You've hit your weekly limit" },
	"asks-failed-cloud": { reason: "provider_error", code: "cloud_sign_in", words: "Sign in to Codex." },
	"asks-failed-unknown": { reason: "provider_error", error: "unknown", words: "exit 1" },
	"asks-failed-resting": { reason: "usage_limit", words: "You've hit your limit" },
	"asks-failed-model": LIMITED,
	"asks-failed-model-moving": LIMITED,
	"asks-failed-model-failed": LIMITED,
	"asks-failed-model-untold": LIMITED,
	"asks-failed-model-waits": LIMITED,
	"asks-failed-model-waits-input": LIMITED,
	"asks-failed-model-waits-byhand": LIMITED,
};
const failedTurn = FAILED[scene];
/** Its last turn left changes in the cloud. */
const cloudChanges = scene === "cloud-changes";
const asking = scene in ASKING ? ASKING[scene] : undefined;
const listedAgent = ([displayState, answers]: readonly [string, boolean]): HubProbeSession => ({
	session_id: "session-login",
	session_name: agentName,
	workspace_id: "qa",
	session_class: failedTurn || cloudChanges ? "chat_owned" : "standalone",
	...(failedTurn || cloudChanges ? { agent_chat: true } : {}),
	lifecycle: scene === "unfinished" || scene === "unfinished-ended" ? "exited" : "ready",
	provider_id: "claude",
	runner_principal: "qa",
	runner_instance: "i",
	channel_epoch: "e",
	host_instance_id: "h",
	terminal_epoch: "epoch-login",
	capabilities: [],
	ready: scene !== "unfinished" && scene !== "unfinished-ended",
	...(scene === "unfinished" ? { last_conversation: true, resume_session: true } : {}),
	box_id: "this-laptop",
	box_label: computer,
	approval_answer: answers,
	...(scene === "asks-options" || scene === "asks-resume" ? { question_answer: true } : {}),
	presentation: {
		displayState: displayState as never,
		...(failedTurn && { turnFailure: { reason: failedTurn.reason, error: failedTurn.error } }),
		...(scene === "asks-failed-limit" || scene === "asks-failed-terminal-limit" ? { atLimit: true as const } : {}),
		activityAt: now - 2 * MINUTE,
		projectName: "dure",
		kind: "agent",
		provider: cloudChanges ? "codex" : "claude",
		agentId: "agent-login",
		...(scene === "unfinished"
			? {
					unfinished: {
						episode: "rest:term:agent-login:1",
						trigger: "ended" as const,
						worktree: {
							uncommittedFiles: 4,
							unpushedCommits: 1,
							branch: "agent/token-refresh-migration",
						},
						lastSentence:
							document.documentElement.lang === "ko"
								? "토큰 갱신 수정 사항을 커밋하기 전에 턴이 끝났어요."
								: "Ran out of turns before committing the token refresh fix.",
						observedAtMs: now - 6 * MINUTE,
						dismissable: true,
					},
				}
			: {}),
		...(scene === "unfinished-ended"
			? {
					unfinished: {
						episode: "rest:term:agent-login:0",
						trigger: "ended" as const,
						cause: "no_completed_turn" as const,
						observedAtMs: now - 12 * MINUTE,
						dismissable: true,
					},
				}
			: {}),
		...(scene.startsWith("goes-on") ? { recoveryFault: {
			...(scene === "goes-on-unknown" ? {} : { cause: "connection_lost" }),
			...(query.has("choice") ? { attemptId: "attempt-1" } : {}),
		} } : {}),
		...(scene === "goes-on" || scene === "goes-on-unknown" ? { continuesAtMs: now + MINUTE } : {}),
		...(scene.startsWith("continues-model") ? { continuesAtMs: now + 100 * MINUTE } : {}),
		...(query.has("limit") ? { limitResetsAtMs: now + Number(query.get("limit")) * MINUTE } : {}),
		...(modelOffer ? { goOnWithModel: modelOffer } : {}),
		...(modelWait ? { modelChangeWaits: modelWait } : {}),
		...(scene === "go-on-untold" ? { goOnUntold: true as const } : {}),
		...(scene === "asks-failed-resting" ? { restingSinceMs: now - 60 * MINUTE } : {}),
		...(scene === "asks-resume" ? { terminalDialog: true as const, resumeChoice: "resume-7", rememberResume: true } : {}),
		question: scene === "asks-resume" ? undefined : {
			attentionId: "attention-2",
			request: {
				questions: [{ question: "Which fix should I make?", options: [{ label: "Keep the old tokens for a week" }, { label: "Sign everyone out once" }], otherAnswer: true }],
				dialogName: "Which fix should I make?",
			},
		},
		approval: {
			attentionId: "attention-1",
			request: {
				toolName: "Bash",
				summary: "pnpm vitest run src/auth/session.test.ts",
				choices: ["approve", "approve_always", "deny"],
				dialogName: "approve Bash: pnpm vitest run src/auth/session.test.ts",
				whole: true,
			},
		},
	},
});
/** What the failed agent's own chat reads, for the card's reader. */
const failedTimeline = ({ reason, error, code, words }: (typeof FAILED)[string]): AgentChatTimeline => {
	const of = { client_message_id: "prompt" };
	return {
		provider_id: code ? "codex" : "claude",
		items: [
			{ kind: "message", sequence: 1, role: "user", text: "Fix the build", ...of },
			{ kind: "turn_failure_cause", sequence: 2, error, ...of },
			{ kind: "error", sequence: 3, message: words, ...(code ? { code } : {}), ...of },
			{ kind: "status", sequence: 4, state: "turn_failed", reason, ...of },
		],
		history_complete: true,
		latest: 4,
		latest_failure: { sequence: 4, user_input: "Fix the build" },
		pending: [],
		queued: [],
	};
};
const chatRequests = createHomeChatRequests({
	read: async () => (failedTurn ? { outcome: "timeline", timeline: failedTimeline(failedTurn) } : { outcome: "refused" }),
	approvalGate: () => createApprovalGate({ enabled: () => false, confirm: async () => "passed", refused: () => {} }),
	changed: () => view.asked(),
	readAgain: () => {},
});
const listing = () => ({
	census: [],
	hubs: [{ hubId: "laptop", hubLabel: computer, reachable: true, sessions: asking ? [listedAgent(asking)] : [] }],
	layout: { desktop_order: [], placements: {} },
	said: [{ id: "laptop", label: computer, reachable: true, readAtMs: now, rows: [row] }],
	chatFailures: chatRequests.failures(),
});
const cloud = createTalkCloud({
	agent: () => talkAgentRow(listing(), recentKey("laptop", row.conversation)),
	read: async () => ({ outcome: "timeline", timeline: {
		provider_id: "codex",
		items: [{ kind: "cloud_changes", sequence: 1, place: "waiting", branch: "codex/fix-login-test-4k2", seen_by: (query.get("seen") ?? "private") as "private" }],
		history_complete: true, latest: 1, pending: [], queued: [],
	} }),
	post: (body, clientId) => view.post(body, clientId),
	changed: () => view.asked(),
	storage: { getItem: () => null, setItem: () => {} },
});
const unfinishedChoices = createUnfinishedChoices({
	changed: () => view.asked(),
	readAgain: () => {},
	dismiss: async () => ({ outcome: "dismissed" }),
});
const asks =
	asking &&
	(() =>
		talkAskCard(
			{
				listing,
				answers: () => ({}),
				chatAnswers: () => chatRequests.answers(),
				open: () => {},
				answer: async () => {},
				retryTurn: (card) => chatRequests.retry(card),
				...(scene === "asks-failed-limit" || scene === "asks-failed-terminal-limit" || scene === "asks-failed-signin" || modelOffer || modelWait || (scene === "asks-failed-terminal" && query.has("limit")) ? { switchAccount: () => () => {} } : {}),
				modelOffer: createModelOfferPresses({
					apply: async () => ({ applied: true, code: null }),
					hubs: () => listing().hubs,
					refresh: async () => {},
					changed: () => view.asked(),
				}),
				faultChoices: () => ({ of: () => (query.get("choice") || undefined) as FaultChoiceState | undefined, choose: async () => {} }),
				unfinishedChoices: () => unfinishedChoices,
			},
			{ key: recentKey("laptop", row.conversation) } as RecentListRow,
			(body, clientId) => view.post(body, clientId),
		));

const view = createTalkView({
	row,
	...(waiting || scene === "no-output" ? { terminal: () => () => {} } : {}),
	...(paired ? { secrets: {
		available: () => true,
		inspect: async () => {
			if (scene === "secret-expired") return { result: "expired" };
			if (scene === "secret-stopped") return { result: "stopped", label: "Example only", agent: "release-review" };
			return { result: "held", label: "Example only", source: { kind: "phone", name: "Study phone" },
				deadlineMs: Date.now() + 3600000, repeated: scene === "secret-until" };
		},
		give: async () => scene === "secret-unknown" ? { result: "unknown" } : { result: "refused", reason: "no_room" },
		takeBack: async () => ({ result: "taken_back" }),
	} } : {}),
	...(asks ? { asks: () => asks() ?? cloud.card() } : {}),
	...(scene === "account" ? { launch: { seq: seq - 1, notice: { reason: "first", leftPercent: 43, resetsAtMs: now + 21.5 * 60 * MINUTE,
		name: query.has("long") ? "client-project-shared-account" : "Home" } } } : {}),
	computer,
	...(scene === "server" ? { files: false } : {}),
	...(scene === "choice-update" ? { unanswered: () => ({ why: "talk.question.update" }) } : {}),
	...(scene === "choice-server" ? { unanswered: () => ({ why: "talk.question.server" }) } : {}),
	query: async (asked) => {
		if (asked.read === "file") return fileAnswer(asked);
		if (scene !== "versions-older" || asked.read !== "timeline") return reached({ result: { answer } });
		// Fourteen a page, each a moment later than it was asked for.
		await new Promise((resolve) => setTimeout(resolve, 150));
		const { range } = asked;
		const before = typeof range === "object" && "before" in range ? range.before : Number.POSITIVE_INFINITY;
		const held = (messages as { seq: number }[]).filter((each) => each.seq < before);
		return reached({ result: { answer: { answer: "messages", with: { messages: held.slice(-14), more: held.length > 14 } } } });
	},
	command,
	...(away && scene !== "empty" ? { kept: { readAtMs: now - 95 * MINUTE, answer } } : {}),
	keep: () => {},
	draft: { read: () => draft || undefined, write: () => {} },
	copyText: async () => true,
	showFile: () => (scene === "files-failed" ? Promise.reject("no_app") : Promise.resolve()),
});
if (cloudChanges) cloud.follow(true);
if (failedTurn) {
	const cards = () => openRequests(homeRows(listing()).rows, undefined, chatRequests.failures());
	chatRequests.observe(cards());
	// No computer answers this page, so the message does not go.
	if (scene === "asks-failed-refused") setTimeout(() => void chatRequests.retry(cards()[0]), 200);
}
// `&works` has its agent work now, as home's row for it says.
view.agentWorks(scene === "working"
	? { turnClock: turnClock(now), workingSinceMs: ahead ? now : now - 10 * MINUTE, programReport: query.has("report") ? "Running tests" : undefined }
	: scene === "no-output" ? { turnClock: turnClock(now), quietSinceMs: now - 83 * MINUTE }
	: scene === "heavy-turn"
		? { turnClock: turnClock(now), heavyTurnWait: { program: "cargo", ahead: 1, sinceMs: now - 2 * MINUTE } }
		: query.has("works"));
document.getElementById("root")!.append(
	renderAgentChatScreen(
		{ title: agentName, machine: `dure · ${computer}` },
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
const soon = () => new Promise((passed) => setTimeout(passed, 10));
if (scene === "suggestions-sent" || scene === "suggestions-refused") {
	while (!document.querySelector(".talk__suggestions button:enabled")) await soon();
	document.querySelector<HTMLButtonElement>(".talk__suggestions button")!.click();
	await view.sent();
}
if (scene === "secret-refused" || scene === "secret-unknown") {
	while (!document.querySelector(".talk-question button")) await soon();
	document.querySelector<HTMLButtonElement>(".talk-question button")!.click();
}
if (scene === "missed-again" || scene === "missed-refused") {
	while (!document.querySelector(".talk__again")) await soon();
	document.querySelector<HTMLButtonElement>(".talk__again")!.click();
}
if (scene === "sending" || scene === "attach-refused") {
	document.querySelector<HTMLButtonElement>(".chat__send")!.click();
	const refused = t("talk.refused.update", { computer });
	while (!halted && !document.body.textContent?.includes(refused)) await soon();
	document.documentElement.dataset.tapped = "all";
}
if (scene === "choice-several" || scene === "fields" || scene === "choice-refused") {
	const card = () => document.querySelector<HTMLElement>(".talk-question");
	while (!card()?.querySelector("button")) await soon();
	if (scene === "fields") {
		const input = card()!.querySelectorAll("input")[1]!;
		input.value = "after 18:00";
		input.dispatchEvent(new Event("input"));
	} else {
		const options = card()!.querySelectorAll<HTMLButtonElement>(".talk-question__option");
		for (const index of scene === "choice-refused" ? [1] : [0, 2]) options[index]!.click();
		while (scene === "choice-refused" && !card()!.querySelector(".talk-question__note")) await soon();
	}
	document.documentElement.dataset.tapped = "all";
}
if (scene === "files-opening" || scene === "files-failed") {
	const chips = () => [...document.querySelectorAll<HTMLButtonElement>(".chat__file--opens")];
	while (chips().length === 0) await soon();
	if (scene === "files-opening") for (const last of chips().slice(-1)) last.click();
	// One file opens at a time: each is answered before the next is tapped.
	else
		for (const chip of chips()) {
			chip.click();
			while (chip.getAttribute("aria-busy") === "true") await soon();
		}
	document.documentElement.dataset.tapped = "all";
}
if (scene === "reply-update" || scene === "reply-not-allowed") {
	while (!document.querySelector(".talk__reply-bar:not([hidden])")) await soon();
	document.querySelector<HTMLButtonElement>(".chat__send")!.click();
	const refused = t(scene === "reply-update" ? "talk.refused.replyUpdate" : "talk.refused.replyNotAllowed", { computer });
	while (!document.body.textContent?.includes(refused)) await soon();
	document.documentElement.dataset.tapped = "all";
}
if (scene === "versions-open") {
	while (!document.querySelector(".talk__versions > summary")) await soon();
	document.querySelector<HTMLElement>(".talk__versions > summary")!.click();
}
