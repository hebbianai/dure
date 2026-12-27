/**
 * The phone's account chooser with a fixture model, for design captures
 * (`accounts.html`, #1925): `&lang=en|ko` as the other pages. The work
 * account is an Antigravity one, which has no limit over every model, so
 * its tightest quota alone describes it; the home account has no reading.
 *
 * `&state=waits|cancelling|stayed` (#3902): a switch to the home account that
 * waits until the session is idle, the sheet while a press on that account
 * takes the switch back, and what it says once that is done.
 */
import "../src/styles.css";
import { accountPress } from "../src/accountSwitch";
import { renderAccountSheet } from "../src/accountSwitchView";
import type { SessionAccountChoice, SessionAccountOutcome } from "../src/sessionAccountWire";
import { watchTextSize } from "../src/textSize";
import { applyQaLanguage } from "./language";

const query = new URLSearchParams(location.search);
applyQaLanguage(query);
watchTextSize();

const state = query.get("state");
const waits = state === "waits" || state === "cancelling";
const home: SessionAccountChoice = { account_id: "acct-home", label: "home", current: false, pending: waits, agent_ran: true };
const accounts: SessionAccountChoice[] = [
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
	home,
];
/** The sheet's words for the computer's answer to a press on the home account. */
const said = (outcome: SessionAccountOutcome["outcome"], waiting: boolean) => {
	const pressed = { ...home, pending: waiting };
	return accountPress([accounts[0], accounts[1], pressed], pressed).notice({
		outcome,
		accounts: [],
		detail: null,
		code: null,
	});
};

const nothing = () => {};
document.querySelector("#root")?.replaceChildren(
	renderAccountSheet(
		{
			session: "agy-review",
			computer: "MacBook Pro",
			stage: {
				kind: "ready",
				accounts,
				...(state === "waits" && { notice: said("scheduled", false) }),
				...(state === "cancelling" && { switching: home }),
				...(state === "stayed" && { notice: said("switched", true) }),
			},
		},
		{ dismiss: nothing, reload: nothing, choose: nothing, cancelSwitch: nothing, confirm: nothing, cancelConfirm: nothing },
	),
);
