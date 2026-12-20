import "../src/styles.css";
import { withKey, withoutKey } from "@/lib/state/orderedKeys";
import {
	renderHomeScreen,
	type CensusActions,
	type CensusModel,
} from "../src/censusView";
import { keyAskKey } from "../src/homeKeyAsk";
import { TALKS_FOLD } from "../src/homeTalks";
import { needsYouKey } from "../src/homeNeedsYou";
import type { HubKeyAsk } from "../src/keyAskWire";
import { homeRows, markedAgentId, nextHomeRests } from "../src/homeProjection";
import { saveHomeViewOptions } from "../src/homeViewPreferences";
import { savePhoneUpdateDismissal } from "../src/phoneUpdate";
import { preserveHomeScroll } from "../src/homeScroll";
import { attachPullToRefresh } from "../src/pullToRefresh";
import { agentSettingActions, agentSettingMenuItem } from "../src/agentSettings";
import iconArrowUpRight from "../src/assets/icon-arrow-up-right.svg";
import iconInfo from "../src/assets/icon-info.svg";
import iconKey from "../src/assets/icon-key.svg";
import { t } from "../src/i18n";
import { renderSessionRowMenu, type RowMenuItem } from "../src/sessionRowMenu";
import {
	asServed,
	createCatchtypeFixture,
	createHomeFixture,
	type EndedScenario,
	type FinishedScenario,
	type HeldScenario,
	HOST_TAB,
	type HostScenario,
	type IdleScenario,
	type RecoveryScenario,
	withHost,
} from "./homeFixture";
import { applyQaLanguage } from "./language";
import { applyQaStore } from "./store";
import { watchTextSize } from "../src/textSize";
import { type TalksScenario, talksFixture } from "./talkFixture";

// `?ended=none|few|many` picks how many agents ended, `&idle=none|few|many`
// how many rest for over an hour (many is the founder's catchtype case) and
// `&held=none|few|many` how many have unsent text holding their messages and
// `&recovery=none|few|many` how many wait for a limit on their own account.
// `&open` opens every fold of the first group and `&open=idle` one of them;
// `&at=fold`, `&at=end`, `&at=finished` (Has a result, or where it would
// stand) or `&at=<session id>` scrolls there for a capture, and
// `&menu=<session id>` opens that row's long-press menu over it. `&lang=en|ko`
// sets the phone's language first. `&screen=none` serves it from a hub with no
// screen attached, which keeps no row's state; `&live` has that hub read its
// agents' Hosts, so it serves their states (#1246 S4), and `&silent=<n>` has
// the n-th of the rows it serves (from 0) be one whose Host it could not
// read. With the screen attached, `&hub=<n>` makes the last n rows ones the
// screen does not seat, served by the hub alike. `&agents=<n>` keeps the
// first n rows. `&update=one|two|many` has one, two or three paired computers
// serve newer phone features than this version shows (a close puts the line
// away in this browser until `&feature=<n>` names a newer one). The line
// waits for `&store=<version>` to list a later phone than this one (`store.ts`).
// `&unreadable=one|two|many` adds one, two or three paired computers whose
// lists this version can't read, and `&unreadable=only` makes the served one
// such a computer, so nothing is listed.
// `&finished=founder` is the founder's Has a result case (#1958), and
// `&finished=chat` has chat-owned agents' results beside a terminal one's;
// `&swipe=<px>` holds the first result card that far into a swipe,
// `&dismiss=all` closes every card with its close button, and `&demo` plays
// a swipe back, a swipe out and a close for a recording.
// `&keys=one|twice|both|unnamed|problem` has server keys wait on the person
// (#1787): one to accept here, one the computer checks twice, both on two
// computers, one with no label or asker, or one whose answer was refused.
// `&talks=one|few|many|old` has agents that said something to the person
// (#2824): one, three, 40 of which 12 wait, or some of a computer that can't
// be reached. `&open=talks` shows all of them.
// `&host=on|off|down|computer` pairs a full Host's own hub beside the computer
// (#2247), which lists that Host's agents too: both answering, the computer
// off, or the Host's hub out of reach and that account's rows from the phone's
// own SSH server or from the computer; `&desktop=host` opens the tab of the
// Host's own group, `&dismissed=host` has the person dismiss the Host's
// result by the computer's card, and `&renamed` has them rename the Host's
// first agent on the computer.
const query = new URLSearchParams(location.search);
applyQaLanguage(query);
await applyQaStore(query);
watchTextSize();
const idle = (query.get("idle") ?? "none") as IdleScenario;
const agents = query.get("agents");
const servedRows = asServed(
	idle === "many"
		? createCatchtypeFixture()
		: createHomeFixture(
				(query.get("ended") ?? "few") as EndedScenario,
				idle,
				(query.get("held") ?? "none") as HeldScenario,
				(query.get("recovery") ?? "none") as RecoveryScenario,
				(query.get("finished") ?? "few") as FinishedScenario,
			),
	query.get("screen") !== "none",
	agents === null ? undefined : Number(agents),
	{
		rows: Number(query.get("hub") ?? 0),
		live: query.has("live"),
		silent: query.has("silent") ? Number(query.get("silent")) : undefined,
	},
);
// `&answers=none`: no agent's last answer could be read, so no result card
// stands, as for an agent that reported no conversation.
const served: CensusModel =
	query.get("answers") === "none" ? { ...servedRows, finishedAnswers: {} } : servedRows;
const ahead = ({ one: 1, two: 2, many: 3 } as Record<string, number>)[query.get("update") ?? ""] ?? 0;
const feature = Number(query.get("feature") ?? 2);
const listing: CensusModel = withHost(ahead
	? {
			...served,
			hubs: [
				served.hubs[0],
				{ hubId: "studio", hubLabel: "Studio Mac mini", reachable: true, sessions: [] },
				{ hubId: "build", hubLabel: "build-server-seoul-02.internal", reachable: true, sessions: [] },
			]
				.slice(0, ahead)
				.map((hub) => ({ ...hub, newerPhoneFeature: feature })),
		}
	: served, query.get("host") as HostScenario | null, query.get("dismissed") === "host", query.has("renamed"));
const keyScene = query.get("keys");
const keyAsk = (patch: Partial<HubKeyAsk> = {}): HubKeyAsk => ({
	host_id: "host-db",
	host_label: "Build box (eu)",
	name: "[db.example.internal]:2222",
	key_type: "ssh-ed25519",
	fingerprint: "SHA256:x80AO2xVZ5LZayXYSMt7RXjxipgrIW+ISwM7oACcd2A",
	since: "2026-12-15T03:01:00Z",
	asked_by: "builder-2",
	plain: true,
	...patch,
});
const twice = keyAsk({
	host_id: "host-gate",
	host_label: "Gateway",
	name: "gate.example.com",
	key_type: "ecdsa-sha2-nistp256",
	fingerprint: "SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU",
	since: "2026-12-15T02:58:00Z",
	asked_by: "deploy-lead",
	plain: false,
});
const keyHubs: CensusModel["hubs"] = keyScene
	? [
			{
				...listing.hubs[0],
				keyAsks:
					keyScene === "twice"
						? [twice]
						: keyScene === "unnamed"
							? [keyAsk({ host_label: null, asked_by: null })]
							: [keyAsk()],
			},
			...listing.hubs.slice(1),
			...(keyScene === "both"
				? [
						{
							hubId: "studio",
							hubLabel: "Studio Mac mini",
							reachable: true,
							sessions: [],
							keyAsks: [twice],
						},
					]
				: []),
		]
	: listing.hubs;
const unreadable = query.get("unreadable");
const outdated =
	unreadable === "only"
		? listing.hubs.map(({ hubId, hubLabel }) => ({ hubId, hubLabel }))
		: [
				{ hubId: "studio-old", hubLabel: "Studio Mac mini" },
				{ hubId: "build-old", hubLabel: "build-server-seoul-02.internal" },
				{ hubId: "qa-old", hubLabel: "QA Mac" },
			].slice(0, ({ one: 1, two: 2, many: 3 } as Record<string, number>)[unreadable ?? ""] ?? 0);
const group = listing.layout.desktop_order[0];
const opened = query.get("open");
let model: CensusModel = {
	...listing,
	...(query.get("desktop") === "host" && { desktop: HOST_TAB }),
	hubs: keyHubs,
	keyAnswers:
		keyScene === "problem"
			? {
					[keyAskKey({ hubId: listing.hubs[0].hubId, hubLabel: "", ask: keyAsk() })]: {
						state: "failed",
						problem: "home.keyAsk.notTrusted",
					},
				}
			: {},
	...(unreadable === "only" && { census: [], hubs: [] }),
	unread: { awaiting: [], outdated },
	said: talksFixture(
		(query.get("talks") ?? "none") as TalksScenario,
		homeRows(listing, Date.now()).rows.flatMap((row) => markedAgentId(row) ?? []),
	),
	// As a phone that has just read this listing once.
	rests: nextHomeRests(new Map(), listing, Date.now()),
	foldsOpen:
		opened === null
			? []
			: (opened ? opened.split(",") : ["idle", "ended"]).map((kind) =>
					kind === TALKS_FOLD ? kind : `${kind}:${group}`,
				),
};
const root = document.getElementById("home-qa")!;
function draw(): void {
	root.replaceChildren(renderHomeScreen(model, actions));
	const body = root.querySelector<HTMLElement>(".home__body")!;
	attachPullToRefresh(
		body,
		body.querySelector<HTMLElement>(".home__pull")!,
		actions.refresh,
		() => body.scrollTop,
	);
}
const actions: CensusActions = {
	open: (source) => {
		model = { ...model, opening: source.session.session_id };
		preserveHomeScroll(root, draw);
	},
	setFoldOpen: (fold, open) => {
		model = { ...model, foldsOpen: (open ? withKey : withoutKey)(model.foldsOpen ?? [], fold) };
		preserveHomeScroll(root, draw);
	},
	selectDesktop: (desktop) => {
		model = { ...model, desktop };
		draw();
	},
	// As the app's record: the card stays away until the agent's next turn.
	dismissFinished: (card) => {
		model = {
			...model,
			seenResults: new Map(model.seenResults).set(card.key, card.view.activityAt ?? 0),
		};
		preserveHomeScroll(root, draw);
	},
	pair: () => {},
	settings: () => {},
	hold: () => {},
	openLink: () => {},
	dismissPhoneUpdate: (notice) => {
		savePhoneUpdateDismissal(notice);
		preserveHomeScroll(root, draw);
	},
	// The answer lands at once: the card leaves, as it does on a phone.
	answerApproval: (card) => {
		const attentionId = card.approval?.attentionId;
		if (!attentionId) return;
		model = {
			...model,
			approvalAnswers: {
				...model.approvalAnswers,
				[needsYouKey(card)]: { attentionId, state: "sent" },
			},
		};
		preserveHomeScroll(root, draw);
	},
	// As an answer that landed: the card leaves.
	answerKey: (card) => {
		model = {
			...model,
			keyAnswers: { ...model.keyAnswers, [keyAskKey(card)]: { state: "sent" } },
		};
		preserveHomeScroll(root, draw);
	},
	refresh: () => {
		model = { ...model, busy: !model.busy };
		preserveHomeScroll(root, draw);
	},
	viewMenu: (viewMenu) => {
		model = { ...model, viewMenu };
		preserveHomeScroll(root, draw);
	},
	changeView: (viewOptions) => {
		saveHomeViewOptions(viewOptions);
		model = {
			...model,
			viewOptions,
			desktop:
				model.viewOptions?.groupBy === viewOptions.groupBy
					? model.desktop
					: undefined,
		};
		preserveHomeScroll(root, draw);
	},
};
draw();
const at = query.get("at");
if (at)
	root
		.querySelector(
			at === "fold"
				? ".home__fold"
				: at === "end"
					? ".home__list > li:last-child"
					: at === "finished"
						? root.querySelector(".finished")
							? ".finished"
							: ".needs-you .home-cards__list > li:last-child"
						: `[data-session-id="${CSS.escape(at)}"]`,
		)
		?.scrollIntoView({ block: at === "end" ? "end" : "center" });

const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** A finger on the first result card, through the card's own touch
 * listeners: it travels `px` to the left in ten steps, `stepMs` apart, and
 * lifts when `lift` is set. */
async function swipeFirstCard(px: number, stepMs: number, lift: boolean): Promise<void> {
	const card = root.querySelector<HTMLElement>(".finished__card");
	if (!card) return;
	const finger = (type: string, x: number) => {
		const event = new Event(type, { bubbles: true, cancelable: true });
		const touches = type === "touchend" ? [] : [{ identifier: 0, clientX: x, clientY: 40 }];
		Object.defineProperty(event, "touches", { value: touches });
		Object.defineProperty(event, "timeStamp", { value: performance.now() });
		card.dispatchEvent(event);
	};
	finger("touchstart", 300);
	for (let step = 1; step <= 10; step += 1) {
		if (stepMs > 0) await pause(stepMs);
		finger("touchmove", 300 - (px * step) / 10);
	}
	if (lift) finger("touchend", 300 - px);
}

/** Every result card closed with its close button, one after another. */
async function dismissAll(): Promise<void> {
	let button = root.querySelector<HTMLButtonElement>(".finished__dismiss");
	while (button) {
		button.click();
		await pause(900);
		button = root.querySelector<HTMLButtonElement>(".finished__dismiss");
	}
}

/** For a recording: a short swipe that springs back, a slow one past the
 * threshold that leaves, then the close button on the card left. */
async function demo(): Promise<void> {
	await pause(2_000);
	await swipeFirstCard(70, 40, true);
	await pause(1_200);
	await swipeFirstCard(200, 40, true);
	await pause(1_500);
	await dismissAll();
}

const swipe = Number(query.get("swipe"));
if (swipe > 0) void swipeFirstCard(swipe, 0, false);
if (query.get("dismiss") === "all") void dismissAll();
if (query.has("demo")) void demo();

/** The long-press menu over one row, with the items `app.ts` builds for an
 * agent: open, switch account, its settings, then its info. */
const menu = query.get("menu");
const held = menu && root.querySelector<HTMLElement>(`[data-session-id="${CSS.escape(menu)}"]`);
if (menu && held) {
	const rect = held.getBoundingClientRect();
	const item = (id: string, label: string, icon: string): RowMenuItem => ({ id, label, icon, run: () => {} });
	const settings = agentSettingActions(model.hubs, menu).map((action) => agentSettingMenuItem(action, () => {}));
	document.body.append(
		renderSessionRowMenu(
			{
				anchor: { top: rect.top, left: rect.left, width: rect.width, height: rect.height },
				title: held.querySelector(".session-row__title")?.textContent ?? menu,
				items: [
					item("open", t("세션 열기"), iconArrowUpRight),
					item("account", t("account.action"), iconKey),
					...settings,
					item("info", t("sessionInfo.action"), iconInfo),
				],
			},
			{ dismiss: () => {} },
		),
	);
}
