import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { credentialSwitcherLabel } from "@/lib/agents/credentialSwitcherLabel";
import { currentLang, type Lang, setLang, t } from "@/lib/i18n";

const work = { id: "account-work", name: "Work" };
const personal = { id: "account-personal", name: "Personal" };
const resting = {
	switching: false,
	accounts: [work, personal],
	currentAccount: personal,
	restingDescription: "Pane account",
};
const waitingFor = (targetCredentialId: string | null, lastError?: string) => ({
	targetCredentialId,
	lastError,
});

describe("credentialSwitcherLabel", () => {
	let lang: Lang;
	beforeEach(() => {
		lang = currentLang();
		setLang("en");
	});
	afterEach(() => setLang(lang));

	it("names the current account at rest", () => {
		expect(credentialSwitcherLabel(resting)).toEqual({
			state: "ready",
			description: "Pane account",
			header: "Pane account",
			status: undefined,
			account: "Personal",
			scheduled: false,
		});
		expect(
			credentialSwitcherLabel({ ...resting, currentAccount: undefined })
				.account,
		).toBe(t("common.default"));
	});

	it("names a waiting switch by its target and keeps the sentence for the tooltip", () => {
		expect(
			credentialSwitcherLabel({ ...resting, pending: waitingFor(work.id) }),
		).toEqual({
			state: "pending",
			description: "Switches to Work after this turn",
			header: "Switches to Work after this turn",
			status: undefined,
			account: "→ Work",
			scheduled: true,
		});
	});

	it("names a waiting switch to a login that goes by its folder's name as its account (#3930)", () => {
		expect(
			credentialSwitcherLabel({
				...resting,
				accounts: [{ ...work, dir: "/accounts/claude-work" }, personal],
				pending: waitingFor("claude-work"),
			}).account,
		).toBe("→ Work");
	});

	it("names a target that is not a listed account", () => {
		const targets: [string | null, string][] = [
			[null, t("common.default")],
			["account-removed", "account-removed"],
		];
		for (const [id, name] of targets) {
			const label = credentialSwitcherLabel({
				...resting,
				pending: waitingFor(id),
			});
			expect(label.account).toBe(t("agents.account.switchTarget", { name }));
			expect(label.description).toBe(
				t("agents.account.switchAfterTurn", { name }),
			);
		}
	});

	it("lets a failed scheduled switch speak in status words alone", () => {
		expect(
			credentialSwitcherLabel({
				...resting,
				pending: waitingFor(work.id, "credential unavailable"),
			}),
		).toEqual({
			state: "error",
			description: t("agents.account.scheduleSwitchFailed", {
				error: "credential unavailable",
			}),
			// Its own sentence says more than the trigger: it was scheduled.
			header: t("agents.account.scheduleSwitchFailed", {
				error: "credential unavailable",
			}),
			status: t("agents.account.switchFailed"),
			account: undefined,
			scheduled: true,
		});
	});

	it("reports an immediate failure on the current account", () => {
		expect(
			credentialSwitcherLabel({ ...resting, failure: "provider unavailable" }),
		).toMatchObject({
			state: "error",
			description: `${t("agents.account.switchFailed")}: provider unavailable`,
			// The trigger above the open menu already says the switch failed.
			header: "provider unavailable",
			status: t("agents.account.switchFailed"),
			account: undefined,
			scheduled: false,
		});
	});

	it("shows a switch the backend admitted as waiting on its account's folder, not as failed (#2662)", () => {
		const sentence = t("agents.accountSwitch.underWay", {
			account: "Work",
			pending: t("agents.accountPending.loginExposed"),
		});
		expect(
			credentialSwitcherLabel({
				...resting,
				failure: `account_switch_under_way: ${sentence}`,
			}),
		).toMatchObject({
			state: "pending",
			description: sentence,
			header: t("agents.accountSwitch.underWayOrChoose", { sentence }),
			status: undefined,
			account: "Personal",
			scheduled: true,
		});
	});

	it("offers another pick only while a switch under way is at its first stage, and says a switch Dure couldn't learn of in time without calling it failed (#2662)", () => {
		const sentence = t("agents.accountSwitch.underWay", {
			account: "Work",
			pending: t("agents.changeUnderWay.keepsTrying"),
		});
		expect(
			credentialSwitcherLabel({
				...resting,
				failure: `account_switch_finishing: ${sentence}`,
				staysOn: { account: "Personal" },
			}),
		).toMatchObject({
			state: "pending",
			description: sentence,
			header: sentence,
			status: undefined,
			scheduled: true,
		});
		const unsure = t("agents.accountSwitch.unconfirmed", { account: "Work" });
		for (const label of [
			credentialSwitcherLabel({
				...resting,
				failure: `account_switch_unconfirmed: ${unsure}`,
			}),
			credentialSwitcherLabel({
				...resting,
				pending: waitingFor(work.id, `account_switch_unconfirmed: ${unsure}`),
			}),
		])
			expect(label).toMatchObject({
				state: "unconfirmed",
				description: unsure,
				status: undefined,
			});
	});

	it("offers the account the agent still runs on as the way to end a switch under way (#3836)", () => {
		const sentence = t("agents.accountSwitch.underWay", {
			account: "Work",
			pending: t("agents.accountPending.loginExposed"),
		});
		const failure = `account_switch_under_way: ${sentence}`;
		expect(
			credentialSwitcherLabel({
				...resting,
				failure,
				staysOn: { account: "Personal" },
			}).header,
		).toBe(
			t("agents.accountSwitch.underWayOrStay", {
				sentence,
				account: "Personal",
			}),
		);
		// A backend from before that says it needs an update for it.
		expect(
			credentialSwitcherLabel({
				...resting,
				failure,
				staysOn: { account: "Personal", outdated: true },
			}).header,
		).toBe(
			t("agents.accountSwitch.underWayStayNeedsUpdate", {
				sentence,
				account: "Personal",
			}),
		);
	});

	it("shows a switch that waited for the turn and then met an admitted switch's check as waiting (#2662)", () => {
		const sentence = t("agents.accountSwitch.underWay", {
			account: "Work",
			pending: t("agents.accountPending.loginExposed"),
		});
		expect(
			credentialSwitcherLabel({
				...resting,
				pending: waitingFor(work.id, `account_switch_under_way: ${sentence}`),
			}),
		).toMatchObject({
			state: "pending",
			description: sentence,
			header: t("agents.accountSwitch.underWayOrChoose", { sentence }),
			status: undefined,
			account: "→ Work",
			scheduled: true,
		});
	});

	it("lets a running switch speak over a waiting one", () => {
		expect(
			credentialSwitcherLabel({
				...resting,
				switching: true,
				pending: waitingFor(work.id),
			}),
		).toMatchObject({
			state: "switching",
			description: t("agents.account.switchInProgress"),
			status: t("agents.account.switchInProgress"),
			account: undefined,
		});
	});
});
