import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import { homeDir } from "@/lib/ipc";
import { readFile } from "@/lib/ipc/files";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { qaLog } from "@/lib/qa/qaLog";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** What work-conversation-images-home-setup.mjs wrote: ended Claude agents
 * whose last conversations hold one pasted image, many (with a composer file
 * reference and two that cannot show), and a token with no image. */
interface Fixture {
	agents: Agent[];
	few: string;
	many: string;
	none: string;
}

/** What a phase shows in view once settled: at least `loaded` images its
 * rows have read, the line that says how many could not be shown (none when
 * absent), nothing still loading, and `text`. */
interface Expected {
	loaded: number;
	unavailable?: string;
	text: string;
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

function conversation(key: string): HTMLElement | null {
	return document.querySelector<HTMLElement>(
		`[data-work-agent="${CSS.escape(key)}"] [data-slot="work-conversation"]`,
	);
}

/** The conversation's images in view, as a person sees them, and its
 * bubbles' words. Rows the timeline renders past the view are left out:
 * their images are read only as they near it. */
function imageFacts(key: string) {
	const root = conversation(key);
	const shown = root?.getBoundingClientRect();
	const inView = (element: Element) => {
		const { top, bottom } = element.getBoundingClientRect();
		return Boolean(shown && bottom > shown.top && top < shown.bottom);
	};
	const thumbnails = Array.from(
		root?.querySelectorAll<HTMLImageElement>(
			'[data-slot="message-images"] img',
		) ?? [],
	).filter(inView);
	const loading = Array.from(
		root?.querySelectorAll<HTMLElement>(
			'[data-slot="message-images"] [aria-busy="true"]',
		) ?? [],
	).filter(inView);
	const unavailable = Array.from(
		root?.querySelectorAll<HTMLElement>(
			'[data-slot="message-images-unavailable"]',
		) ?? [],
	).filter(inView);
	return {
		thumbnails: thumbnails.map((image) => {
			// The frame is the thumbnail a person sees: its box is the one the
			// row held before the bytes arrived.
			const frame = image.parentElement as HTMLElement;
			const box = frame.getBoundingClientRect();
			const style = getComputedStyle(frame);
			let opacity = 1;
			for (let node: Element | null = image; node; node = node.parentElement) {
				opacity *= Number(getComputedStyle(node).opacity);
			}
			const bubble = image.closest("article")?.getBoundingClientRect();
			return {
				withinBubble: Boolean(
					bubble &&
						box.left >= bubble.left - 0.5 &&
						box.right <= bubble.right + 0.5,
				),
				loaded: image.complete && image.naturalWidth > 0,
				alt: image.alt,
				height: box.height,
				width: box.width,
				top: Math.round(box.top),
				naturalRatio: image.naturalWidth / Math.max(1, image.naturalHeight),
				ratio: box.width / Math.max(1, box.height),
				border: style.borderTopWidth,
				radius: style.borderTopLeftRadius,
				fit: getComputedStyle(image).objectFit,
				opacity,
				opens: frame.tagName === "BUTTON",
				/** The message's images, and how its bubble frames them. */
				siblings:
					image
						.closest('[data-slot="message-images"]')
						?.querySelectorAll("img, [aria-busy]").length ?? 0,
				frame: image.closest("article")?.dataset.frame ?? null,
				fill: getComputedStyle(image.closest("article") as Element)
					.backgroundColor,
			};
		}),
		loading: loading.length,
		unavailable: unavailable.map((line) => ({
			text: line.textContent,
			height: line.getBoundingClientRect().height,
		})),
		bubbles: Array.from(
			root?.querySelectorAll<HTMLElement>("article") ?? [],
			(bubble) => bubble.textContent ?? "",
		),
	};
}

function visible(key: string, text: string) {
	const root = conversation(key);
	if (!root) return false;
	const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
	for (let node = walker.nextNode(); node; node = walker.nextNode()) {
		if (!node.textContent?.includes(text)) continue;
		const range = document.createRange();
		range.selectNodeContents(node);
		const { top, bottom } = range.getBoundingClientRect();
		const shown = root.getBoundingClientRect();
		return top >= shown.top - 0.5 && bottom <= shown.bottom + 0.5;
	}
	return false;
}

function settled(key: string, expected: Expected) {
	const facts = imageFacts(key);
	return (
		visible(key, expected.text) &&
		facts.thumbnails.filter(({ loaded }) => loaded).length >= expected.loaded &&
		(expected.unavailable === undefined ||
			facts.unavailable.some(({ text }) => text === expected.unavailable)) &&
		facts.loading === 0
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
			await readFile(`${home}/work-conversation-images-captured-${phase}`);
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

/** Inside the real App in WKWebView: ended Claude agents' last
 * conversations in the Work view, read through the app's own transcript
 * reader and image read, in light and dark, and one image opened in the
 * viewer. The `before` stage (the base frontend) only shows the same
 * conversations, so it expects no images. */
async function run(
	report: (phase: string, facts?: object) => void,
	before: boolean,
) {
	const home = await homeDir();
	check(
		home.includes("/dure-work-conversation-images.") && home.endsWith("/home"),
		"Work conversation images QA escaped its disposable HOME",
	);
	const fixture = JSON.parse(
		(await readFile(`${home}/work-conversation-images-fixture.json`)).content,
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
	const none = (text: string): Expected => ({ loaded: 0, text });
	const twoUnavailable = t("agents.chat.image.unavailableCount", { count: 2 });
	const scrollTo = (key: string, end: "top" | "bottom") => () => {
		const scroller =
			conversation(key)?.querySelector<HTMLElement>('[role="log"] > div');
		if (scroller)
			scroller.scrollTop = end === "top" ? 0 : scroller.scrollHeight;
	};
	const phases: [string, string, Expected, (() => void)?][] = [
		[
			"few-light",
			fixture.few,
			before ? none("What is wrong?") : { loaded: 1, text: "What is wrong?" },
		],
		[
			"few-dark",
			fixture.few,
			before ? none("What is wrong?") : { loaded: 1, text: "What is wrong?" },
		],
		[
			"many-light",
			fixture.many,
			before
				? none("compare it with the diagram")
				: {
						loaded: 1,
						unavailable: twoUnavailable,
						text: "compare it with the diagram",
					},
		],
		[
			"many-dark",
			fixture.many,
			before
				? none("compare it with the diagram")
				: {
						loaded: 1,
						unavailable: twoUnavailable,
						text: "compare it with the diagram",
					},
		],
		[
			"many-top-light",
			fixture.many,
			before
				? none("Which one is off?")
				: { loaded: 3, text: "Which one is off?" },
			scrollTo(fixture.many, "top"),
		],
		[
			"many-top-dark",
			fixture.many,
			before
				? none("Which one is off?")
				: { loaded: 3, text: "Which one is off?" },
			scrollTo(fixture.many, "top"),
		],
		["none-light", fixture.none, none("[Image #9] the release notes")],
		["none-dark", fixture.none, none("[Image #9] the release notes")],
	];
	for (const [phase, key, expected, scroll] of phases) {
		useWorkConversationStore
			.getState()
			.select(agentKey(LOCAL_BACKEND_PROFILE, key));
		await holdTheme(phase);
		// The rows read each image as it nears the view: a phase is measured
		// once the ones in view have arrived or left a tile.
		await waitFor(
			`The ${phase} images did not settle (${JSON.stringify(
				conversation(key) ? imageFacts(key) : null,
			)})`,
			() => {
				scroll?.();
				return Boolean(conversation(key)) && settled(key, expected);
			},
			90_000,
		);
		dismissNotices();
		await painted();
		report(phase, {
			dark: document.documentElement.classList.contains("dark"),
			...imageFacts(key),
		});
		await captured(home, phase);
	}
	if (!before) {
		for (const phase of ["viewer-light", "viewer-dark"]) {
			useWorkConversationStore
				.getState()
				.select(agentKey(LOCAL_BACKEND_PROFILE, fixture.few));
			await holdTheme(phase);
			const open = conversation(fixture.few)?.querySelector<HTMLButtonElement>(
				'[data-slot="message-images"] button',
			);
			check(open, "The pasted image has no control that opens it");
			open.click();
			await waitFor("The image viewer did not open", () => {
				const image = document.querySelector<HTMLImageElement>(
					'[role="dialog"] img',
				);
				return Boolean(image?.complete && image.naturalWidth > 0);
			});
			await painted();
			const dialog = document.querySelector<HTMLElement>('[role="dialog"]');
			const image = dialog?.querySelector("img");
			report(phase, {
				dark: document.documentElement.classList.contains("dark"),
				viewer: {
					title: dialog?.querySelector("h2")?.textContent ?? null,
					imageWidth: image?.getBoundingClientRect().width ?? 0,
					zoomIn: Boolean(
						dialog?.querySelector(
							`[aria-label=${JSON.stringify(t("panels.imageViewer.zoomIn"))}]`,
						),
					),
					viewport: { width: innerWidth, height: innerHeight },
				},
			});
			await captured(home, phase);
			document.dispatchEvent(
				new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
			);
			await waitFor(
				"The image viewer did not close",
				() => !document.querySelector('[role="dialog"]'),
			);
			// Focus goes back to the thumbnail, so Esc goes on to close the
			// column that holds the conversation.
			await waitFor(
				"Closing the viewer did not give focus back to the thumbnail",
				() => document.activeElement === open,
			);
		}
	}
	report("done");
}

export async function runWorkConversationImagesProbe() {
	const params = new URLSearchParams(location.search);
	const proof = params.get("qaWorkConversationImages");
	if (!import.meta.env.DEV || !proof) return;
	const before = params.get("stage") === "before";
	const report = (phase: string, facts: object = {}) =>
		qaLog(`work-conversation-images-${phase}`, { proof, ...facts });
	try {
		report("started");
		await run(report, before);
	} catch (error) {
		report("failed", {
			error: error instanceof Error ? error.message : String(error),
		});
	}
}
