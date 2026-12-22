import "../src/styles.css";
import {
	renderHomeScreen,
	type CensusActions,
	type CensusModel,
} from "../src/censusView";
import { keyAskKey } from "../src/homeKeyAsk";
import { unreadHubs } from "../src/hubs";
import { needsYouKey } from "../src/workWaits";
import { quietHubs } from "./quietHubs";
import type { HubKeyAsk } from "../src/keyAskWire";
import { homeRows, markedAgentId } from "../src/homeProjection";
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
	type HeldScenario,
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
// `&at=end` or `&at=<session id>` scrolls there for a capture, and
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
// `&keys=one|twice|both|unnamed|problem` has server keys wait on the person
// (#1787): one to accept here, one the computer checks twice, both on two
// computers, one with no label or asker, or one whose answer was refused.
// `&talks=one|few|many|old` has agents that said something to the person
// (#2824): one, three, 40 of which 12 wait, or some of a computer that can't
// be reached. `&search[=<words>]` opens Search with those words, and
// `&scope=waiting|working|pinned` takes that quick scope.
// `&host=on|off|down|computer` pairs a full Host's own hub beside the computer
// (#2247), which lists that Host's agents too: both answering, the computer
// off, or the Host's hub out of reach and that account's rows from the phone's
// own SSH server or from the computer; `&renamed` has the person rename the
// Host's first agent on the computer.
// `&quiet=one|two` pairs only computers that have not answered for days (#2537).
const query = new URLSearchParams(location.search);
applyQaLanguage(query);
await applyQaStore(query);
watchTextSize();
const idle = (query.get("idle") ?? "none") as IdleScenario;
const agents = query.get("agents");
const served = asServed(
	idle === "many"
		? createCatchtypeFixture()
		: createHomeFixture(
				(query.get("ended") ?? "few") as EndedScenario,
				idle,
				(query.get("held") ?? "none") as HeldScenario,
				(query.get("recovery") ?? "none") as RecoveryScenario,
			),
	query.get("screen") !== "none",
	agents === null ? undefined : Number(agents),
	{
		rows: Number(query.get("hub") ?? 0),
		live: query.has("live"),
		silent: query.has("silent") ? Number(query.get("silent")) : undefined,
	},
);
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
	: served, query.get("host") as HostScenario | null, query.has("renamed"));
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
const scope = query.get("scope");
let model: CensusModel = {
	...listing,
	...(query.has("search") && {
		search: {
			query: query.get("search") ?? "",
			...(scope === "waiting" || scope === "working" || scope === "pinned" ? { scope: { kind: scope } } : {}),
		},
	}),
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
		homeRows(listing).rows.flatMap((row) => markedAgentId(row) ?? []),
	),
};
const quiet = query.get("quiet");
if (quiet !== null) {
	const { hubs, errors } = quietHubs(quiet === "two" ? ["laptop", "server"] : ["laptop"]);
	model = {
		...model,
		census: [],
		hubs: [],
		computers: { paired: hubs.length, connected: 0 },
		unread: unreadHubs(hubs, {}, errors),
	};
}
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
	search: (search) => {
		model = { ...model, search };
		draw();
	},
	typed: (search) => {
		model = { ...model, search };
	},
};
draw();
const at = query.get("at");
if (at)
	root
		.querySelector(at === "end" ? ".work-rows:last-of-type > li:last-child" : `[data-session-id="${CSS.escape(at)}"]`)
		?.scrollIntoView({ block: at === "end" ? "end" : "center" });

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
				title: held.querySelector(".work-row__name")?.textContent ?? menu,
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
