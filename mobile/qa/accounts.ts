/**
 * The phone's account chooser with a fixture model, for design captures
 * (`accounts.html`, #1925): `&lang=en|ko` as the other pages. The work
 * account is an Antigravity one, which has no limit over every model, so
 * its tightest quota alone describes it; the home account has no reading.
 *
 * `&state=waits|cancelling|stayed` (#3902): a switch to the home account that
 * waits until the session is idle, the sheet while a press on that account
 * takes the switch back, and what it says once that is done. The states of
 * another provider are `providerMoveFixture.ts`'s.
 */
import "../src/styles.css";
import { accountPress, refusalText } from "../src/accountSwitch";
import { renderAccountSheet } from "../src/accountSwitchView";
import type { SessionAccountChoice, SessionAccountOutcome } from "../src/sessionAccountWire";
import { watchTextSize } from "../src/textSize";
import { applyQaLanguage } from "./language";
import { providerMoveState } from "./providerMoveFixture";

const query = new URLSearchParams(location.search);
applyQaLanguage(query);
watchTextSize();

const state = query.get("state");
const waits = state === "waits" || state === "cancelling";
const now = new Date();
const todayAt = (hour: number, minute: number) =>
	new Date(now.getFullYear(), now.getMonth(), now.getDate(), hour, minute, 0).getTime();
const inDays = (days: number) => now.getTime() + days * 24 * 60 * 60 * 1000;
const home: SessionAccountChoice = { account_id: "acct-home", label: "home", current: false, pending: waits, agent_ran: true };
const outsideProjectLong = "enterprise-billing-and-customer-portal-v2";
const outsidePersonalConfirmable: SessionAccountChoice = {
	account_id: "acct-personal",
	label: "personal",
	current: false,
	pending: false,
	outside_project: outsideProjectLong,
	outside_project_confirm: {
		agent_id: "agent-review",
		project_id: "proj-billing",
		project_name: outsideProjectLong,
		set_tag: "v1:fixture",
	},
	usage: { used_percent: 100, window: "five_hour", resets_in: "2h 10m" },
	login_expires_at_ms: inDays(3),
	agent_ran: false,
};
const accounts: SessionAccountChoice[] =
	state === "outsideProject" ||
	state === "outsideProjectList" ||
	state === "outsideProjectConfirm" ||
	state === "outsideProjectNotAllowed"
	? [
			{
				account_id: "acct-work",
				label: "work",
				current: true,
				pending: false,
				usage: { used_percent: 42, window: "five_hour", resets_in: "2h 15m" },
				agent_ran: true,
			},
			{
				account_id: "acct-backup",
				label: "backup",
				current: false,
				pending: true,
				outside_project: outsideProjectLong,
				usage: { used_percent: 15, window: "weekly", resets_in: "4d 3h" },
				agent_ran: true,
			},
			{
				account_id: "acct-spare",
				label: "spare",
				current: false,
				pending: false,
				usage: { used_percent: 28, window: "five_hour", resets_in: "3h 10m" },
				agent_ran: true,
			},
			state === "outsideProject"
				? {
						account_id: "acct-personal",
						label: "personal",
						current: false,
						pending: false,
						outside_project: outsideProjectLong,
						usage: { used_percent: 8, window: "five_hour", resets_in: "4h 50m" },
						agent_ran: true,
					}
				: outsidePersonalConfirmable,
		]
	: state === "expiring"
	? [
			{ current: false, pending: false },
			{
				account_id: "acct-work",
				label: "work",
				current: true,
				pending: false,
				usage: { used_percent: 40, window: "weekly", resets_in: "2d 4h" },
				login_expires_at_ms: inDays(1),
				agent_ran: true,
			},
			{
				account_id: "acct-personal",
				label: "personal",
				current: false,
				pending: false,
				usage: { used_percent: 28, window: "five_hour", resets_in: "2h 15m" },
				login_expires_at_ms: inDays(5),
				agent_ran: true,
			},
			{
				account_id: "acct-fresh",
				label: "fresh",
				current: false,
				pending: false,
				usage: { used_percent: 5, window: "weekly", resets_in: "6d 12h" },
				login_expires_at_ms: inDays(12),
				agent_ran: true,
			},
			{
				account_id: "acct-spare",
				label: "spare",
				current: false,
				pending: false,
				signed_out: { since_ms: todayAt(9, 15), last_seen: "login_expired" },
				agent_ran: true,
			},
		]
	: state === "signedOut"
	? [
			{ current: false, pending: false },
			{
				account_id: "acct-work",
				label: "work",
				current: true,
				pending: false,
				signed_out: { since_ms: todayAt(22, 41), last_seen: "login_refused" },
				agent_ran: true,
			},
			{
				account_id: "acct-personal",
				label: "personal",
				current: false,
				pending: true,
				usage: { used_percent: 28, window: "five_hour", resets_in: "2h 15m" },
				agent_ran: true,
			},
			{
				account_id: "acct-spare",
				label: "spare",
				current: false,
				pending: false,
				signed_out: { since_ms: todayAt(9, 15), last_seen: "login_expired" },
				agent_ran: true,
			},
		]
	: [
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
const isClaude =
	state === "signedOut" ||
	state === "expiring" ||
	state === "outsideProject" ||
	state === "outsideProjectList" ||
	state === "outsideProjectConfirm" ||
	state === "outsideProjectNotAllowed";
document.querySelector("#root")?.replaceChildren(
	renderAccountSheet(
		providerMoveState(state, "MacBook Pro") ?? {
			session: isClaude ? "claude-review" : "agy-review",
			computer: "MacBook Pro",
			provider: isClaude ? "claude" : "antigravity",
			stage: {
				kind: "ready",
				accounts,
				...(state === "waits" && { notice: said("scheduled", false) }),
				...(state === "cancelling" && { switching: home }),
				...(state === "stayed" && { notice: said("switched", true) }),
				...(state === "outsideProjectConfirm" && { confirm: outsidePersonalConfirmable }),
				...(state === "outsideProjectNotAllowed" && {
					notice: {
						tone: "error",
						text: refusalText("phone_not_allowed", null, { computer: "MacBook Pro" }),
					},
				}),
			},
		},
		{ dismiss: nothing, reload: nothing, choose: nothing, cancelSwitch: nothing, confirm: nothing, cancelConfirm: nothing, chooseMove: nothing, confirmMove: nothing, cancelMove: nothing, reloadMove: nothing },
	),
);
