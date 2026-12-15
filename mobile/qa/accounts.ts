/**
 * The phone's account chooser with a fixture model, for design captures
 * (`accounts.html`, #1925): `&lang=en|ko` as the other pages. The work
 * account is an Antigravity one, which has no limit over every model, so
 * its tightest quota alone describes it; the home account has no reading.
 */
import "../src/styles.css";
import { renderAccountSheet } from "../src/accountSwitchView";
import { watchTextSize } from "../src/textSize";
import { applyQaLanguage } from "./language";

applyQaLanguage(new URLSearchParams(location.search));
watchTextSize();

const nothing = () => {};
document.querySelector("#root")?.replaceChildren(
	renderAccountSheet(
		{
			session: "agy-review",
			computer: "MacBook Pro",
			stage: {
				kind: "ready",
				accounts: [
					{ current: false, pending: false },
					{
						account_id: "acct-work",
						label: "work",
						current: true,
						pending: false,
						separate_limits: [
							{ name: "Gemini Models", used_percent: 41, window: "weekly", resets_in: "3d 1h" },
						],
						agent_ran: true,
					},
					{ account_id: "acct-home", label: "home", current: false, pending: false, agent_ran: true },
				],
			},
		},
		{ dismiss: nothing, reload: nothing, choose: nothing, confirm: nothing, cancelConfirm: nothing },
	),
);
