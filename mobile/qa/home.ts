import "../src/styles.css";
import { withKey, withoutKey } from "@/lib/state/orderedKeys";
import {
	renderHomeScreen,
	type CensusActions,
	type CensusModel,
} from "../src/censusView";
import { needsYouKey } from "../src/homeNeedsYou";
import { nextHomeRests } from "../src/homeProjection";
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
	type HeldScenario,
	type IdleScenario,
	type RecoveryScenario,
} from "./homeFixture";
import { applyQaLanguage } from "./language";
import { applyQaStore } from "./store";

// `?ended=none|few|many` picks how many agents ended, `&idle=none|few|many`
// how many rest for over an hour (many is the founder's catchtype case) and
// `&held=none|few|many` how many have unsent text holding their messages and
// `&recovery=none|few|many` how many wait for a limit on their own account.
// `&open` opens every fold of the first group and `&open=idle` one of them;
// `&at=fold`, `&at=end` or `&at=<session id>` scrolls there for a capture, and
// `&menu=<session id>` opens that row's long-press menu over it. `&lang=en|ko`
// sets the phone's language first. `&screen=none` serves it from a hub with no
// screen attached, which keeps no row's state, and `&agents=<n>` keeps the
// first n rows. `&update=one|two|many` has one, two or three paired computers
// serve newer phone features than this version shows (a close puts the line
// away in this browser until `&feature=<n>` names a newer one). The line
// waits for `&store=<version>` to list a later phone than this one (`store.ts`).
const query = new URLSearchParams(location.search);
applyQaLanguage(query);
await applyQaStore(query);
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
);
const ahead = ({ one: 1, two: 2, many: 3 } as Record<string, number>)[query.get("update") ?? ""] ?? 0;
const feature = Number(query.get("feature") ?? 2);
const listing: CensusModel = ahead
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
	: served;
const group = listing.layout.desktop_order[0];
const opened = query.get("open");
let model: CensusModel = {
	...listing,
	// As a phone that has just read this listing once.
	rests: nextHomeRests(new Map(), listing, Date.now()),
	foldsOpen:
		opened === null
			? []
			: (opened ? opened.split(",") : ["idle", "ended"]).map((kind) => `${kind}:${group}`),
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
					: `[data-session-id="${CSS.escape(at)}"]`,
		)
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
