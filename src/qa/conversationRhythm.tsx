import { createRoot } from "react-dom/client";
import { AgentChatSurface } from "@/components/agents/chat/AgentChatSurface";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import { t } from "@/lib/i18n";
import { homeDir } from "@/lib/ipc";
import { readFile } from "@/lib/ipc/files";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { qaLog } from "@/lib/qa/qaLog";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { qaChatSessionView } from "@/qa/chatSessionViewFixture";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** What conversation-rhythm-home-setup.mjs wrote: ended Claude agents with
 * a short and a long conversation, and the long one's turns. */
interface Fixture {
	agents: Agent[];
	few: string;
	many: string;
	conversation: [prompt: string, answer: string][];
}

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

async function waitFor(
	message: string,
	ready: () => boolean,
	timeoutMs = 60_000,
) {
	const deadline = performance.now() + timeoutMs;
	while (!ready()) {
		check(performance.now() < deadline, message);
		await new Promise((done) => setTimeout(done, 50));
	}
}

/** Two frames, so a change has painted before it is measured. */
const painted = () =>
	new Promise((done) =>
		requestAnimationFrame(() => requestAnimationFrame(done)),
	);

const round = (value: number) => Math.round(value * 10) / 10;

const last = <T,>(values: readonly T[]): T | undefined =>
	values[values.length - 1];

function overlaps(element: Element, top: number, bottom: number) {
	const box = element.getBoundingClientRect();
	return box.bottom > top && box.top < bottom;
}

/** The transcript's rows in view and the space between each two, as a person
 * sees it: a row is what one timeline row draws (a bubble, an answer, a tool
 * strip), so the space a footer reserves counts as space. A space above a
 * prompt separates two turns; one in a turn separates its rows. A turn's
 * footer with words (how long it worked, how it ended) is marked: its row
 * stands in that space. Also the copy actions in view and the turn
 * separation token, measured on the surface. */
function rhythmFacts(surface: Element) {
	const log = surface.querySelector<HTMLElement>('[role="log"]');
	check(log, "The transcript is missing");
	const shown = log.getBoundingClientRect();
	const rows = Array.from(
		log.querySelectorAll<HTMLElement>(
			"[data-agent-chat-row-anchors] > :first-child",
		),
	).filter((row) => overlaps(row, shown.top, shown.bottom));
	const footers = Array.from(
		log.querySelectorAll<HTMLElement>("[data-agent-turn-footer]"),
	);
	const spaces = rows.slice(1).map((row, index) => {
		const above = rows[index]!.getBoundingClientRect().bottom;
		const below = row.getBoundingClientRect().top;
		return {
			kind: row.tagName === "ARTICLE" ? "turn" : "row",
			space: round(below - above),
			footerWords: footers.some(
				(footer) =>
					overlaps(footer, above, below) && footer.textContent?.trim(),
			),
		};
	});
	const sample = document.createElement("div");
	sample.className = "h-chat-turn";
	log.append(sample);
	const token = sample.getBoundingClientRect().height;
	sample.remove();
	return {
		dark: document.documentElement.classList.contains("dark"),
		rows: rows.length,
		spaces,
		turnToken: round(token),
		copyActions: footers
			.filter((footer) => overlaps(footer, shown.top, shown.bottom))
			.map((footer) => {
				const copy = footer.querySelector<HTMLButtonElement>(
					`[aria-label=${JSON.stringify(t("agents.chat.copyResponse"))}]`,
				);
				return {
					position: getComputedStyle(footer).position,
					footerHeight: round(footer.getBoundingClientRect().height),
					words: footer.textContent?.trim() ?? "",
					copy: copy
						? {
								height: round(copy.getBoundingClientRect().height),
								opacity: getComputedStyle(copy).opacity,
								tabIndex: copy.tabIndex,
							}
						: null,
				};
			}),
	};
}

function visible(surface: Element, text: string) {
	const walker = document.createTreeWalker(surface, NodeFilter.SHOW_TEXT);
	const shown = surface.getBoundingClientRect();
	for (let node = walker.nextNode(); node; node = walker.nextNode()) {
		if (!node.textContent?.includes(text)) continue;
		const range = document.createRange();
		range.selectNodeContents(node);
		const { top, bottom } = range.getBoundingClientRect();
		return top >= shown.top - 0.5 && bottom <= shown.bottom + 0.5;
	}
	return false;
}

/** The last copy action in view that has nothing beside it and a next
 * prompt below it, shown the way a pointer over its turn shows it (the QA
 * window never matches :hover) and focused the way Tab reaches it. Says where
 * it sits between the turn's last row and the next prompt, and whether
 * showing it moved any row. */
async function revealCopy(surface: Element) {
	const label = JSON.stringify(t("agents.chat.copyResponse"));
	const log = surface.querySelector<HTMLElement>('[role="log"]');
	check(log, "The transcript is missing");
	const shown = log.getBoundingClientRect();
	const all = Array.from(
		log.querySelectorAll<HTMLElement>(
			"[data-agent-chat-row-anchors] > :first-child",
		),
	);
	const copy = last(
		Array.from(
			log.querySelectorAll<HTMLButtonElement>(
				`[data-agent-turn-footer] [aria-label=${label}]`,
			),
		).filter((button) => {
			const { bottom } = button.getBoundingClientRect();
			return (
				overlaps(button, shown.top, shown.bottom) &&
				!button.closest("[data-agent-turn-footer]")?.textContent?.trim() &&
				all.some((row) => {
					const { top } = row.getBoundingClientRect();
					return top >= bottom && top < shown.bottom;
				})
			);
		}),
	);
	check(copy, "No copy action is in view above a next prompt");
	const rows = () => all.map((row) => round(row.getBoundingClientRect().top));
	const hidden = rows();
	copy.style.opacity = "1";
	copy.focus();
	await painted();
	const box = copy.getBoundingClientRect();
	const above = last(
		all.filter((row) => row.getBoundingClientRect().bottom <= box.top + 4),
	);
	const below = all.find((row) => row.getBoundingClientRect().top >= box.top);
	return {
		moved: JSON.stringify(rows()) !== JSON.stringify(hidden),
		focused: document.activeElement === copy,
		copy: { top: round(box.top), bottom: round(box.bottom) },
		lastRowBottom: above ? round(above.getBoundingClientRect().bottom) : null,
		nextPromptTop: below ? round(below.getBoundingClientRect().top) : null,
		restore: () => {
			copy.style.opacity = "";
			copy.blur();
		},
	};
}

/** A Chat session's rows for `conversation`: each turn with its prompt and
 * answer. The fifth runs a tool before it answers; the seventh works past a
 * minute, so its footer says so; the ninth answers with a code block, then
 * runs a tool and says one more line. */
function chatRows(conversation: Fixture["conversation"]): AgentTimelineRowV1[] {
	const rows: AgentTimelineRowV1[] = [];
	const push = (
		turn: number,
		atMs: number,
		body: AgentTimelineRowV1["item"]["body"],
	) =>
		rows.push({
			cursor: { epoch: "qa-timeline", sequence: rows.length + 1 },
			item: {
				itemId: `qa-rhythm-${rows.length + 1}`,
				turnId: `qa-turn-${turn}`,
				clientMessageId: `qa-message-${turn}`,
				providerMessageId: null,
				createdAtMs: atMs,
				body,
			},
		});
	const tool = (name: string, input: unknown) =>
		({
			type: "tool",
			toolCallId: `qa-rhythm-${name}`,
			name,
			state: "completed",
			input,
			output: null,
		}) as const;
	const say = (markdown: string) =>
		({ type: "message", role: "assistant", markdown }) as const;
	conversation.forEach(([prompt, answer], turn) => {
		const start = turn * 600_000;
		push(turn, start, {
			type: "lifecycle",
			state: "turn_started",
			detail: null,
		});
		push(turn, start, { type: "message", role: "user", markdown: prompt });
		if (turn === 4) {
			push(
				turn,
				start + 2_000,
				tool("Edit", { file_path: "src/settings/usageTotals.test.ts" }),
			);
		}
		push(turn, start + 4_000, say(answer));
		if (turn === 8) {
			push(turn, start + 5_000, tool("Bash", { command: "pnpm typecheck" }));
			push(turn, start + 8_000, say("It type-checks."));
		}
		push(turn, start + (turn === 6 ? 125_000 : 9_000), {
			type: "lifecycle",
			state: "turn_completed",
			detail: null,
		});
	});
	return rows;
}

function ChatProbeSurface({ rows }: { rows: AgentTimelineRowV1[] }) {
	const typography = useChatContentTypography();
	return (
		<div
			data-qa-conversation-rhythm
			className="fixed inset-0 z-[2147483647] flex flex-col"
			style={{ background: typography.background }}
		>
			<AgentChatSurface
				session={qaChatSessionView({
					identity: {
						agentId: "qa-rhythm-chat",
						backendProfileId: "local",
						interactionSessionId: "qa-rhythm-chat-conversation",
					},
					rows,
				})}
				typography={typography}
			/>
		</div>
	);
}

/** A fresh home raises the first-run tooling notice over the window a
 * minute in; the probe closes it the way a person would. */
function dismissNotices() {
	const close = JSON.stringify(t("common.close"));
	for (const button of document.querySelectorAll<HTMLButtonElement>(
		`section > div > button[aria-label=${close}]`,
	)) {
		button.click();
	}
}

/** Each phase holds until the client has captured the window. */
async function captured(home: string, phase: string) {
	const deadline = performance.now() + 180_000;
	for (;;) {
		dismissNotices();
		try {
			await readFile(`${home}/conversation-rhythm-captured-${phase}`);
			return;
		} catch {
			check(
				performance.now() < deadline,
				`The client did not capture ${phase}`,
			);
			await new Promise((done) => setTimeout(done, 100));
		}
	}
}

async function holdTheme(phase: string) {
	const theme = phase.endsWith("-dark") ? "dark" : "light";
	let steady = 0;
	await waitFor(`The ${phase} theme did not hold`, () => {
		if (useStore.getState().uiPrefs?.theme !== theme) {
			useStore.getState().setUiPrefs({ theme });
		}
		const shown =
			document.documentElement.classList.contains("dark") ===
			(theme === "dark");
		steady = shown ? steady + 1 : 0;
		return steady >= 10;
	});
}

/** Inside the real App in WKWebView: a short and a long conversation in the
 * Work detail, read through the app's own transcript reader, and the long one
 * in Chat, in light and dark, with one copy action shown. Every stage
 * measures the same way, so a base frontend (`before`) gives the comparison. */
async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-conversation-rhythm.") && home.endsWith("/home"),
		"Conversation rhythm QA escaped its disposable HOME",
	);
	const fixture = JSON.parse(
		(await readFile(`${home}/conversation-rhythm-fixture.json`)).content,
	) as Fixture;
	await waitFor("The agent registry did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	useStore.setState((state) => ({
		agents: [...state.agents, ...fixture.agents],
	}));
	useWindowSidebarStore.getState().setTab("work");
	await waitFor(
		"The ended agents did not read Exited",
		() =>
			fixture.agents.every(
				({ id }) => useAgentAttention.getState().displayStates[id] === "exited",
			),
		180_000,
	);
	const lastAnswer = (turns: number) =>
		last(fixture.conversation[turns - 1]![1].split("\n"))!.slice(-24);
	const work = (key: string) =>
		document.querySelector<HTMLElement>(
			`[data-work-agent="${CSS.escape(key)}"] [data-slot="work-conversation"]`,
		);
	const workPhases: [string, string, string][] = [
		["work-few-light", fixture.few, lastAnswer(2)],
		["work-few-dark", fixture.few, lastAnswer(2)],
		["work-many-light", fixture.many, lastAnswer(fixture.conversation.length)],
		["work-many-dark", fixture.many, lastAnswer(fixture.conversation.length)],
	];
	for (const [phase, key, text] of workPhases) {
		useWorkConversationStore
			.getState()
			.select(agentKey(LOCAL_BACKEND_PROFILE, key));
		await holdTheme(phase);
		await waitFor(
			`The ${phase} conversation did not show its last answer`,
			() => {
				const surface = work(key);
				return Boolean(surface && visible(surface, text));
			},
			90_000,
		);
		dismissNotices();
		await painted();
		report(phase, rhythmFacts(work(key)!));
		await captured(home, phase);
	}

	const element = document.createElement("div");
	document.body.append(element);
	const chat = createRoot(element);
	chat.render(<ChatProbeSurface rows={chatRows(fixture.conversation)} />);
	const surface = () =>
		document.querySelector<HTMLElement>("[data-qa-conversation-rhythm]");
	for (const phase of [
		"chat-light",
		"chat-dark",
		"chat-copy-light",
		"chat-copy-dark",
	]) {
		await holdTheme(phase);
		await waitFor(
			`The ${phase} conversation did not show its last answer`,
			() => {
				const shown = surface();
				return Boolean(
					shown && visible(shown, lastAnswer(fixture.conversation.length)),
				);
			},
		);
		await painted();
		const facts = rhythmFacts(surface()!);
		if (phase.startsWith("chat-copy")) {
			const { restore, ...reveal } = await revealCopy(surface()!);
			report(phase, { ...facts, reveal });
			await captured(home, phase);
			restore();
		} else {
			report(phase, facts);
			await captured(home, phase);
		}
	}
	chat.unmount();
	element.remove();
	report("done");
}

export async function runConversationRhythmProbe() {
	const proof = new URLSearchParams(location.search).get(
		"qaConversationRhythm",
	);
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`conversation-rhythm-${phase}`, { proof, ...facts });
	try {
		report("started");
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
