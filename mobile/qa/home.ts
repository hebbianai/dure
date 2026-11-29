import "../src/styles.css";
import { withKey, withoutKey } from "@/lib/work/workViewState";
import {
	renderHomeScreen,
	type CensusActions,
	type CensusModel,
} from "../src/censusView";
import { saveHomeViewOptions } from "../src/homeViewPreferences";
import { preserveHomeScroll } from "../src/homeScroll";
import { attachPullToRefresh } from "../src/pullToRefresh";
import { createHomeFixture, type EndedScenario } from "./homeFixture";

// `?ended=none|few|many` picks how many agents ended; `&open` opens the fold,
// and `&at=fold`, `&at=end` or `&at=<session id>` scrolls there for a capture.
const query = new URLSearchParams(location.search);
let model: CensusModel = {
	...createHomeFixture((query.get("ended") ?? "few") as EndedScenario),
	endedOpen: query.has("open") ? ["Dure"] : [],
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
	setEndedOpen: (group, open) => {
		model = { ...model, endedOpen: (open ? withKey : withoutKey)(model.endedOpen ?? [], group) };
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
