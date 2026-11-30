import "../src/styles.css";
import { withKey, withoutKey } from "@/lib/state/orderedKeys";
import {
	renderHomeScreen,
	type CensusActions,
	type CensusModel,
} from "../src/censusView";
import { nextHomeRests } from "../src/homeProjection";
import { saveHomeViewOptions } from "../src/homeViewPreferences";
import { preserveHomeScroll } from "../src/homeScroll";
import { attachPullToRefresh } from "../src/pullToRefresh";
import {
	createCatchtypeFixture,
	createHomeFixture,
	type EndedScenario,
	type HeldScenario,
	type IdleScenario,
} from "./homeFixture";

// `?ended=none|few|many` picks how many agents ended, `&idle=none|few|many`
// how many rest for over an hour (many is the founder's catchtype case) and
// `&held=none|few|many` how many have unsent text holding their messages.
// `&open` opens every fold of the first group and `&open=idle` one of them;
// `&at=fold`, `&at=end` or `&at=<session id>` scrolls there for a capture.
const query = new URLSearchParams(location.search);
const idle = (query.get("idle") ?? "none") as IdleScenario;
const listing =
	idle === "many"
		? createCatchtypeFixture()
		: createHomeFixture(
				(query.get("ended") ?? "few") as EndedScenario,
				idle,
				(query.get("held") ?? "none") as HeldScenario,
			);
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
	// The answer lands at once: the card leaves, as it does on a phone.
	answerApproval: (card) => {
		const attentionId = card.approval?.attentionId;
		if (!attentionId) return;
		model = {
			...model,
			approvalAnswers: {
				...model.approvalAnswers,
				[attentionId]: { attentionId, state: "sent" },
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
