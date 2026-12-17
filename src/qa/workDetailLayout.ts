import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import { homeDir } from "@/lib/ipc";
import { readFile } from "@/lib/ipc/files";
import { qaLog } from "@/lib/qa/qaLog";
import { useDiffBadges } from "@/lib/scm/status/diffBadgesStore";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** What work-detail-layout-home-setup.mjs wrote: the agents, the leads with
 * a few, five and many managed agents, leads with a few and many whose own
 * conversation shows below them, one that manages nobody, and ended agents
 * whose provider keeps a short and a long last conversation. */
interface Fixture {
	agents: Agent[];
	leads: [few: string, five: string, many: string];
	talking: [few: string, many: string];
	solo: string;
	ended: [solo: string, few: string, many: string];
}

/** What each ended agent's last conversation shows: the short one from its
 * first message to its last, the long one its last exchange, where a long
 * history opens (its older rows are not rendered until scrolled to). */
const ENDED_TEXT = {
	few: ["Rename the billing feature flags", "After 0.4 ships"],
	many: [
		"Write up what changed for the team.",
		"The note is in docs/testing.md",
	],
	/** A talking lead's last exchange, below the agents it manages. */
	talking: ["split it among workers", "Started a worker for each part"],
} as const;

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

async function waitFor(
	message: string,
	ready: () => boolean,
	timeoutMs = 30_000,
) {
	const deadline = performance.now() + timeoutMs;
	while (!ready()) {
		check(performance.now() < deadline, message);
		await new Promise((done) => setTimeout(done, 50));
	}
}

/** Two frames, so a store change has painted before it is measured. */
const painted = () =>
	new Promise((done) =>
		requestAnimationFrame(() => requestAnimationFrame(done)),
	);

function column(key: string): HTMLElement | null {
	return document.querySelector<HTMLElement>(
		`[data-work-column="${CSS.escape(key)}"]`,
	);
}

/** What one column shows, measured the way a person sees it, with whether
 * its conversation shows `expected` texts, the last in view. */
function columnFacts(key: string, expected: readonly string[] = []) {
	const root = column(key);
	check(root, `No Work column for ${key}`);
	const managed = root.querySelector<HTMLElement>('[data-slot="work-managed"]');
	const conversation = root.querySelector<HTMLElement>(
		'[data-slot="work-conversation"]',
	);
	const details = managed?.querySelector("details");
	// The fold's body, then the scroller FoldLine caps its rows in.
	const scroller = details?.querySelector<HTMLElement>(":scope > div > div");
	const detail = root.querySelector<HTMLElement>(":scope > section");
	// The room below the header the rows share with the conversation.
	const body = conversation?.parentElement;
	const rows = Array.from(
		managed?.querySelectorAll<HTMLElement>('[data-slot="agent-row"]') ?? [],
	);
	const activities = rows.map((row) => {
		const line = Array.from(row.querySelectorAll<HTMLElement>("span")).find(
			(span) =>
				span.textContent?.startsWith(t("agents.row.asked", { prompt: "" })),
		);
		const style = line ? getComputedStyle(line) : undefined;
		return line && style
			? {
					clamp: style.webkitLineClamp,
					height: line.getBoundingClientRect().height,
					lineHeight: Number.parseFloat(style.lineHeight),
				}
			: null;
	});
	const rect = (element: Element | null | undefined) => {
		if (!element) return null;
		const { top, bottom, height } = element.getBoundingClientRect();
		return { top, bottom, height };
	};
	/** Where the first thing a label paints starts: its dot (an empty
	 * element) or its words (text), whatever padding holds them. */
	const labelLeft = (element: Element | null | undefined) => {
		if (!element) return null;
		const walker = document.createTreeWalker(
			element,
			NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT,
		);
		for (let node = walker.nextNode(); node; node = walker.nextNode()) {
			if (node instanceof Text && node.textContent?.trim()) {
				const range = document.createRange();
				range.selectNodeContents(node);
				return range.getBoundingClientRect().left;
			}
			if (node instanceof HTMLElement && node.childNodes.length === 0) {
				return node.getBoundingClientRect().left;
			}
		}
		return null;
	};
	const card = root.querySelector("header");
	const cardRow = card?.querySelector<HTMLElement>('[data-slot="agent-row"]');
	// The detail's controls: in the card's frame beside its row, or on a
	// line of their own under it.
	const showInSpace = Array.from(card?.querySelectorAll("button") ?? []).find(
		(button) =>
			(button.getAttribute("aria-label") ?? button.textContent) ===
			t("work.detail.showInSpace"),
	);
	const controlsLine =
		showInSpace && card
			? Array.from(card.children).find((child) => child.contains(showInSpace))
			: undefined;
	const log = conversation?.querySelector('[role="log"]');
	const visible = (text: string) => {
		const walker = document.createTreeWalker(
			conversation ?? root,
			NodeFilter.SHOW_TEXT,
		);
		for (let node = walker.nextNode(); node; node = walker.nextNode()) {
			if (!node.textContent?.includes(text)) continue;
			const range = document.createRange();
			range.selectNodeContents(node);
			const { top, bottom } = range.getBoundingClientRect();
			const shown = conversation?.getBoundingClientRect();
			return Boolean(
				shown && top >= shown.top - 0.5 && bottom <= shown.bottom + 0.5,
			);
		}
		return false;
	};
	return {
		/** Whether the conversation reads its transcript, and whether it
		 * offers a composer or reports a failure. */
		transcript: {
			shows: expected.map(
				(text) => conversation?.textContent?.includes(text) ?? false,
			),
			lastVisible:
				expected.length > 0 && visible(expected[expected.length - 1]),
			composer: Boolean(conversation?.querySelector("textarea")),
			alert: Boolean(conversation?.querySelector('[role="alert"]')),
			none: Boolean(
				conversation?.textContent?.includes(t("work.conversation.none")),
			),
			/** The line an ended session shows in place of the composer. */
			endedLine:
				conversation
					?.querySelector('[data-slot="session-message"] [role="status"]')
					?.textContent ?? null,
			/** The space, in CSS pixels, between each answer's last line and
			 * the next prompt: the transcript's turn rhythm. */
			turnGaps: turnGaps(conversation),
		},
		/** Each vertical band of the detail, top to bottom. */
		bands: {
			header: rect(card),
			card: rect(cardRow),
			controls: controlsLine
				? {
						ownLine: Boolean(cardRow && !controlsLine.contains(cardRow)),
						...rect(controlsLine),
					}
				: null,
			managed: rect(managed),
			conversation: rect(conversation),
			transcript: rect(log),
			/** The composer, or the line an ended session shows in its place. */
			tail:
				log && conversation
					? conversation.getBoundingClientRect().bottom -
						log.getBoundingClientRect().bottom
					: null,
		},
		managed: managed
			? {
					open: details?.open ?? false,
					summary: details?.querySelector("summary")?.textContent ?? null,
					labelLeft: labelLeft(details?.querySelector("summary > span")),
					variants: rows.map((row) => row.dataset.variant),
					rowDotLeft:
						rows[0]?.firstElementChild?.getBoundingClientRect().left ?? null,
					activities,
					rect: rect(managed),
					scroller: scroller
						? {
								height: scroller.getBoundingClientRect().height,
								scrollHeight: scroller.scrollHeight,
								clientHeight: scroller.clientHeight,
								scrollTop: scroller.scrollTop,
								// The ends that say more rows are hidden, and the
								// fade the window paints for them.
								moreAbove: scroller.dataset.moreAbove === "true",
								moreBelow: scroller.dataset.moreBelow === "true",
								mask: getComputedStyle(scroller).maskImage,
							}
						: null,
					borderTop: getComputedStyle(managed).borderTopWidth,
					borderColor: getComputedStyle(managed).borderTopColor,
				}
			: null,
		conversation: rect(conversation),
		detailHeight: detail?.getBoundingClientRect().height ?? null,
		bodyHeight: body?.getBoundingClientRect().height ?? null,
		cardSaysManaged: Boolean(
			card?.textContent?.includes(t("agents.row.manages", { n: "" }).trim()),
		),
	};
}

/** The gap between each prompt and the last line of text rendered above
 * it, in rendered (not virtualized-away) order. */
function turnGaps(conversation: Element | null): number[] {
	if (!conversation) return [];
	const gaps: number[] = [];
	let lastBottom: number | undefined;
	const walker = document.createTreeWalker(
		conversation,
		NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT,
	);
	for (let node = walker.nextNode(); node; node = walker.nextNode()) {
		if (node instanceof HTMLElement && node.tagName === "ARTICLE") {
			if (lastBottom !== undefined) {
				gaps.push(Math.round(node.getBoundingClientRect().top - lastBottom));
			}
			lastBottom = node.getBoundingClientRect().bottom;
		} else if (
			node instanceof Text &&
			node.textContent?.trim() &&
			!node.parentElement?.closest("article")
		) {
			const range = document.createRange();
			range.selectNodeContents(node);
			const { bottom, height } = range.getBoundingClientRect();
			if (height > 0) lastBottom = bottom;
		}
	}
	return gaps;
}

/** A column's card: how wide its column is, its controls and diff badge,
 * where its first line ends against the controls, and where the lines
 * below it end. */
function cardFacts(key: string) {
	const root = column(key);
	const card = root?.querySelector<HTMLElement>(
		'header [data-slot="agent-row"]',
	);
	const controls = root?.querySelector<HTMLElement>(
		'[data-slot="agent-card-actions"]',
	);
	const lines = card?.lastElementChild;
	const [first, ...below] = Array.from(lines?.children ?? []);
	const end = (element: Element) => element.getBoundingClientRect().right;
	return {
		columnWidth: root?.getBoundingClientRect().width ?? null,
		controls: controls?.querySelectorAll("button").length ?? 0,
		badge: Boolean(first?.querySelector(".font-mono")),
		titleWidth: first?.firstElementChild?.getBoundingClientRect().width ?? null,
		firstLineEnd: first
			? Math.max(...Array.from(first.children, end), 0)
			: null,
		controlsStart: controls?.getBoundingClientRect().left ?? null,
		linesEnd: lines ? end(lines) : null,
		belowEnds: below.map(end),
	};
}

function facts(key: string, beside: string, expected?: readonly string[]) {
	return {
		dark: document.documentElement.classList.contains("dark"),
		viewport: { width: innerWidth, height: innerHeight },
		columns: Array.from(
			document.querySelectorAll<HTMLElement>("[data-work-column]"),
		).map((element) => element.dataset.workColumn),
		shown: columnFacts(key, expected),
		displayState: useAgentAttention.getState().displayStates[key] ?? null,
		beside: key !== beside && column(beside) ? columnFacts(beside) : undefined,
		background: getComputedStyle(document.body).backgroundColor,
	};
}

/** Every column's controls in its action row, the detail's empty note, and
 * which Work list row, or which fold's summary, has focus. */
function columnControls() {
	const keys = Array.from(
		document.querySelectorAll<HTMLElement>("[data-work-column]"),
		(element) => element.dataset.workColumn as string,
	);
	const focused = document.activeElement;
	return {
		dark: document.documentElement.classList.contains("dark"),
		columns: keys,
		controls: Object.fromEntries(
			keys.map((key) => {
				const root = column(key) as HTMLElement;
				const buttons = Array.from(
					root.querySelectorAll<HTMLButtonElement>(
						'[data-slot="work-column-actions"] button',
					),
				);
				return [
					key,
					{
						actions: buttons.map((button) => ({
							label: button.getAttribute("aria-label"),
							disabled: button.disabled,
						})),
						lastRight:
							buttons[buttons.length - 1]?.getBoundingClientRect().right ??
							null,
						columnRight: root.getBoundingClientRect().right,
					},
				];
			}),
		),
		focusedRow:
			focused instanceof HTMLElement &&
			focused.closest('[data-slot="work-list"]')
				? (focused.dataset.agentRowKey ?? null)
				: null,
		focusedFold:
			focused instanceof HTMLElement &&
			focused.matches('[data-slot="work-list"] summary')
				? focused.textContent
				: null,
		empty: Boolean(
			document
				.querySelector('[data-slot="work-detail"]')
				?.textContent?.includes(t("work.detail.empty")),
		),
		labels: {
			moveLeft: t("work.detail.moveLeft"),
			moveRight: t("work.detail.moveRight"),
			pin: t("work.detail.pin"),
			unpin: t("work.detail.unpin"),
			close: t("common.close"),
			ended: t("work.list.ended"),
		},
	};
}

/** A fresh home raises the first-run tooling notice over the window a
 * minute in; the probe closes it the way a person would, so it covers no
 * capture. */
function dismissNotices() {
	const close = JSON.stringify(t("common.close"));
	for (const button of document.querySelectorAll<HTMLButtonElement>(
		`section > div > button[aria-label=${close}]`,
	)) {
		button.click();
	}
}

/** Each phase holds until the client has captured the window, closing a
 * notice that arrives while it waits. */
async function captured(home: string, phase: string) {
	const deadline = performance.now() + 180_000;
	for (;;) {
		dismissNotices();
		try {
			await readFile(`${home}/work-detail-captured-${phase}`);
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

/** Inside the real App in WKWebView: the Work view's detail for an agent
 * that manages a few, five and many agents and for one that manages nobody,
 * in light and dark, folded, and pinned beside another, for ended agents
 * with a short and a long last conversation, and columns closed one by one
 * down to the empty detail. */
async function run(report: (phase: string, facts?: object) => void) {
	const home = await homeDir();
	check(
		home.includes("/dure-work-detail-layout.") && home.endsWith("/home"),
		"Work detail QA escaped its disposable HOME",
	);
	const fixture = JSON.parse(
		(await readFile(`${home}/work-detail-fixture.json`)).content,
	) as Fixture;
	await waitFor("The agent registry did not hydrate", () =>
		useStore.persist.hasHydrated(),
	);
	const seeded = new Set(fixture.agents.map((agent) => agent.id));
	useStore.setState((state) => ({
		agents: [
			...state.agents.filter((agent) => !seeded.has(agent.id)),
			...fixture.agents,
		],
	}));
	useWorkViewStore.getState().setManagedOpen(true);
	useWindowSidebarStore.getState().setTab("work");
	const [few, five, many] = fixture.leads;
	const [fewTalk, manyTalk] = fixture.talking;
	const { solo } = fixture;
	const [, endedFew, endedMany] = fixture.ended;
	// The ended agents read Exited the way a gone session does: the main
	// window's observer meets the Host's not-found and the census agrees.
	await waitFor(
		"The ended agents did not read Exited",
		() =>
			fixture.ended.every(
				(id) => useAgentAttention.getState().displayStates[id] === "exited",
			),
		180_000,
	);
	const show = (selected: string, theme: "light" | "dark") => () => {
		useWorkViewStore.getState().select(selected);
		useStore.getState().setUiPrefs({ theme });
	};
	let headerBeforeFold: number | undefined;

	/** The window shows `phase`'s theme and keeps it for half a second: the
	 * app may still apply its saved appearance just after it starts. */
	const holdTheme = async (phase: string) => {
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
	};

	/** An ended agent's phase settles once its last message has rendered. */
	const ended = (key: string, texts: readonly string[]) => ({
		expected: texts,
		settled: () => columnFacts(key, texts).transcript.shows.every(Boolean),
	});
	const diffBadge = {
		added: 140,
		deleted: 32,
		binary: 0,
		files: 5,
		committed: { added: 120, deleted: 20, binary: 0, files: 3 },
		worktree: { added: 20, deleted: 12, binary: 0, files: 2 },
		ahead: 4,
		behind: 1,
	};
	/** Five controls and a diff badge on a pinned card at the column's least
	 * width, 22rem: four pinned columns and no selection, which would scroll
	 * the last into view. */
	const narrow = (theme: "light" | "dark") => () => {
		useWorkViewStore.setState({
			pinned: [endedFew, endedMany, solo, five],
			selected: null,
		});
		useStore.getState().setUiPrefs({ theme });
	};
	const narrowSettled = {
		expected: ENDED_TEXT.few,
		settled: () => {
			// The app's own poll replaces the badge with what it reads from
			// the fixture's worktree, which has no changes; hold the seeded
			// one (setting the same badge again changes nothing).
			useDiffBadges.getState().setBadge(endedFew, diffBadge);
			return (
				ended(endedFew, ENDED_TEXT.few).settled() &&
				cardFacts(endedFew).badge &&
				document.querySelectorAll("[data-work-column]").length === 4
			);
		},
	};
	const phases: [
		string,
		string,
		() => void | Promise<void>,
		ReturnType<typeof ended>?,
		(() => object)?,
	][] = [
		["five-light", five, show(five, "light")],
		["five-dark", five, show(five, "dark")],
		["few-light", few, show(few, "light")],
		["few-dark", few, show(few, "dark")],
		["many-light", many, show(many, "light")],
		["many-dark", many, show(many, "dark")],
		[
			"few-talk-light",
			fewTalk,
			show(fewTalk, "light"),
			ended(fewTalk, ENDED_TEXT.talking),
		],
		[
			"few-talk-dark",
			fewTalk,
			show(fewTalk, "dark"),
			ended(fewTalk, ENDED_TEXT.talking),
		],
		[
			"many-talk-light",
			manyTalk,
			show(manyTalk, "light"),
			ended(manyTalk, ENDED_TEXT.talking),
		],
		[
			"many-talk-dark",
			manyTalk,
			show(manyTalk, "dark"),
			ended(manyTalk, ENDED_TEXT.talking),
		],
		[
			// Scrolled to the last agent it manages: the rows above fade.
			"many-talk-scrolled-dark",
			manyTalk,
			async () => {
				show(manyTalk, "dark")();
				const scroller = await managedScroller(manyTalk);
				scroller.scrollTop = scroller.scrollHeight;
			},
			ended(manyTalk, ENDED_TEXT.talking),
		],
		["empty-light", solo, show(solo, "light")],
		["empty-dark", solo, show(solo, "dark")],
		[
			"many-folded-dark",
			many,
			async () => {
				show(many, "dark")();
				await waitFor("The many-agent lead did not show", () =>
					Boolean(
						column(many)?.querySelector<HTMLDetailsElement>(
							'[data-slot="work-managed"] details',
						)?.open,
					),
				);
				await painted();
				headerBeforeFold = headerBottom(many);
				column(many)
					?.querySelector<HTMLElement>('[data-slot="work-managed"] summary')
					?.click();
			},
		],
		[
			"ended-few-light",
			endedFew,
			show(endedFew, "light"),
			ended(endedFew, ENDED_TEXT.few),
		],
		[
			"ended-few-dark",
			endedFew,
			show(endedFew, "dark"),
			ended(endedFew, ENDED_TEXT.few),
		],
		[
			"ended-many-light",
			endedMany,
			show(endedMany, "light"),
			ended(endedMany, ENDED_TEXT.many),
		],
		[
			"ended-many-dark",
			endedMany,
			show(endedMany, "dark"),
			ended(endedMany, ENDED_TEXT.many),
		],
		[
			"pinned-light",
			five,
			() => {
				show(solo, "light")();
				useWorkViewStore.getState().pin(five);
				useWorkViewStore.getState().setManagedOpen(true);
			},
		],
		[
			"narrow-light",
			endedFew,
			narrow("light"),
			narrowSettled,
			() => ({ card: cardFacts(endedFew) }),
		],
		[
			"narrow-dark",
			endedFew,
			narrow("dark"),
			narrowSettled,
			() => ({ card: cardFacts(endedFew) }),
		],
	];
	for (const [phase, key, apply, transcript, measure] of phases) {
		await apply();
		await holdTheme(phase);
		// The app reads each worker's last prompt from its transcript on its
		// own; a phase is measured once every open row shows it.
		await waitFor(
			`The ${phase} layout did not settle`,
			() => {
				const root = column(key);
				if (!root) return false;
				if (transcript && !transcript.settled()) return false;
				// The managed fold's, not a tool burst's in the conversation.
				const fold = root.querySelector<HTMLDetailsElement>(
					'[data-slot="work-managed"] details',
				);
				if (!fold) return true;
				if (fold.open !== useWorkViewStore.getState().managedOpen) return false;
				const shown = columnFacts(key).managed;
				return !fold.open || Boolean(shown?.activities.every(Boolean));
			},
			60_000,
		);
		dismissNotices();
		await painted();
		report(phase, {
			managedOpen: useWorkViewStore.getState().managedOpen,
			...(phase === "many-folded-dark"
				? { headerBeforeFold, headerAfterFold: headerBottom(key) }
				: {}),
			...facts(key, solo, transcript?.expected),
			...measure?.(),
		});
		await captured(home, phase);
	}
	useWorkViewStore.setState({ pinned: [], selected: null });

	// Closing columns: three side by side, then the selection's closed with
	// Esc from a control inside it (its ended row is in the closed Ended
	// fold, so focus goes to the fold), then the fold opened and each pinned
	// one closed with its close control, down to the empty detail.
	let escPath: object | undefined;
	const closeOf = (key: string) =>
		column(key)?.querySelector<HTMLButtonElement>(
			'[data-slot="work-column-actions"] button:last-of-type',
		);
	const columnPhases: [
		string,
		readonly string[],
		() => void | Promise<void>,
	][] = [
		[
			"columns-light",
			[five, few, many],
			() => useWorkViewStore.setState({ pinned: [five, few], selected: many }),
		],
		["columns-dark", [five, few, many], () => {}],
		[
			"closed-by-esc-dark",
			[five, few],
			async () => {
				const control = column(many)?.querySelector<HTMLButtonElement>(
					`header button[aria-label=${JSON.stringify(t("work.detail.showInSpace"))}]`,
				);
				check(control, "The selection's column has no control to focus");
				// Cancelable like a real key press, so a handler can claim it.
				const key = (type: string, name: string, target: Element) =>
					target.dispatchEvent(
						new KeyboardEvent(type, {
							key: name,
							bubbles: true,
							cancelable: true,
						}),
					);
				const tooltipOpen = () =>
					Boolean(control.getAttribute("data-state")?.endsWith("open"));
				// Tab moves focus to the control, which opens its tooltip. The QA
				// window takes no focus of its own, so when focus() fires no focus
				// event, the probe delivers the one a focused window would.
				key("keydown", "Tab", document.body);
				control.focus();
				const nativeFocus = tooltipOpen();
				if (!nativeFocus) {
					control.dispatchEvent(new FocusEvent("focusin", { bubbles: true }));
				}
				key("keyup", "Tab", document.body);
				await waitFor("The control's tooltip did not open", tooltipOpen, 5_000);
				key("keydown", "Escape", control);
				await painted();
				escPath = {
					nativeFocus,
					afterFirst: {
						tooltipOpen: tooltipOpen(),
						columns: Array.from(
							document.querySelectorAll<HTMLElement>("[data-work-column]"),
							(element) => element.dataset.workColumn,
						),
					},
				};
				key("keydown", "Escape", control);
			},
		],
		[
			"empty-detail-light",
			[],
			async () => {
				const fold = document.querySelector<HTMLDetailsElement>(
					'[data-slot="work-list"] details:not([open])',
				);
				check(fold, "The Work list has no closed Ended fold");
				fold.querySelector("summary")?.click();
				await waitFor("The Ended fold did not open", () =>
					Boolean(
						fold.open &&
							fold.querySelector(
								`[data-agent-row-key="${CSS.escape(few)}"]`,
							)?.getClientRects().length,
					),
				);
				closeOf(five)?.click();
				closeOf(few)?.click();
			},
		],
		["empty-detail-dark", [], () => {}],
	];
	for (const [phase, expected, apply] of columnPhases) {
		await apply();
		await holdTheme(phase);
		await waitFor(`The ${phase} columns did not settle`, () => {
			const keys = Array.from(
				document.querySelectorAll<HTMLElement>("[data-work-column]"),
				(element) => element.dataset.workColumn,
			);
			return keys.join() === expected.join();
		});
		dismissNotices();
		await painted();
		report(phase, {
			...columnControls(),
			...(phase === "closed-by-esc-dark" ? { escPath } : {}),
		});
		await captured(home, phase);
	}
	report("done");
}

/** The scroller of a column's open managed rows, once they show. */
async function managedScroller(key: string): Promise<HTMLElement> {
	const find = () =>
		column(key)?.querySelector<HTMLElement>(
			'[data-slot="work-managed"] details[open] > div > div',
		);
	await waitFor(`${key}'s managed rows did not show`, () =>
		Boolean(find()?.querySelector('[data-slot="agent-row"]')),
	);
	return find() as HTMLElement;
}

function headerBottom(key: string): number | undefined {
	return column(key)?.querySelector("header")?.getBoundingClientRect().bottom;
}

export async function runWorkDetailLayoutProbe() {
	const proof = new URLSearchParams(location.search).get("qaWorkDetailLayout");
	if (!import.meta.env.DEV || !proof) return;
	const report = (phase: string, facts: object = {}) =>
		qaLog(`work-detail-layout-${phase}`, { proof, ...facts });
	try {
		report("started");
		await run(report);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
