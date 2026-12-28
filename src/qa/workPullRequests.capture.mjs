// Run just these Work side scenes with the standard light/dark capture runner.
// NODE_OPTIONS=--import=./src/qa/workPullRequests.capture.mjs corepack pnpm ui:capture work-side
import { UI_CAPTURE_FIXTURES } from "../../scripts/qa/lib/ui-capture-plan.mjs";

Object.assign(UI_CAPTURE_FIXTURES["work-side"], {
	page: "src/qa/workPullRequests.fixture.html",
	viewport: { width: 832, height: 440 },
	scenes: ["en", "ko"].flatMap((language) =>
		["wide", "narrow"].flatMap((width) =>
			["off", "on"].map((choice) => `${language}-${width}-${choice}`),
		),
	),
});
