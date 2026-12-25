import { describe, expect, it } from "vitest";
import type { AgentRecoveryNote } from "@/lib/agents/agentRowModel";
import { t } from "@/lib/i18n";
import { credentialSwitchFailureDescription } from "@/lib/agents/credentialSwitchFailureDescription";
import { rowAccount } from "@/lib/work/rowAccount";

const RESET = 1_800_000_000_000;
const LABELS: Record<string, string> = { "acc-work": "Work", "acc-spare": "Spare" };
/** The recovery note in a word, so a test reads which note was worded. */
const recoveryText = (note: AgentRecoveryNote) =>
	note.switchingAccount
		? "moving"
		: note.limitResetsAtMs !== undefined
			? "stopped"
			: note.continuesAtMs !== undefined
				? note.heldReason
					? `kept on ${note.heldAccount}`
					: "waits"
				: undefined;
const named = (facts: Partial<Parameters<typeof rowAccount>[0]>) =>
	rowAccount({
		recovery: {},
		current: "Work",
		label: (id) => LABELS[id] ?? id,
		recoveryText,
		...facts,
	});

describe("rowAccount (#3901)", () => {
	it("names no account by default, whatever the agent does", () => {
		for (const state of ["working", "waiting", "input", "blocked", "error", "exited", undefined] as const) {
			expect(named({ state })).toBeUndefined();
		}
	});

	it("names it at its usage limit: stopped there for the person, or waiting for the reset by itself", () => {
		expect(named({ state: "error", recovery: { limitResetsAtMs: RESET } })).toEqual({
			text: "Work",
			why: "Work · stopped",
			acts: true,
		});
		expect(named({ state: "error", recovery: { continuesAtMs: RESET } })).toEqual({
			text: "Work",
			why: "Work · waits",
			acts: false,
		});
		// A wait kept on its account says which in its own words.
		expect(
			named({ state: "error", recovery: { continuesAtMs: RESET, heldReason: "pinned" } }),
		).toEqual({ text: "Work", why: "kept on Work", acts: false });
		// A limit that stopped it says nothing after the agent went on, and one
		// it waited on says nothing once it works again.
		expect(named({ state: "waiting", recovery: { limitResetsAtMs: RESET } })).toBeUndefined();
		expect(named({ state: "working", recovery: { continuesAtMs: RESET } })).toBeUndefined();
	});

	it("names it when it is signed out, also for a provider that exited at its sign-in screen", () => {
		const signedOut = {
			text: "Work",
			why: `Work · ${t("agents.status.signedOut")}`,
			acts: true,
		};
		expect(named({ state: "signedOut" })).toEqual(signedOut);
		expect(named({ state: "exited", signInExit: true })).toEqual(signedOut);
	});

	it("names where a queued switch goes, in its account control's words", () => {
		expect(
			named({ state: "working", queuedSwitch: { targetCredentialId: "acc-spare" } }),
		).toEqual({
			text: t("agents.account.switchTarget", { name: "Spare" }),
			why: t("agents.account.switchAfterTurn", { name: "Spare" }),
			acts: false,
		});
		// Back to the provider's own login is a target too.
		expect(
			named({ state: "working", queuedSwitch: { targetCredentialId: null } })?.text,
		).toBe(t("agents.account.switchTarget", { name: t("common.default") }));
	});

	it("names the account a failed switch left it on, never that the switch still waits", () => {
		const failed = named({
			state: "working",
			queuedSwitch: { targetCredentialId: "acc-spare", lastError: "no such login" },
		});
		expect(failed).toEqual({
			text: "Work",
			why: t("agents.account.scheduleSwitchFailed", { error: "no such login" }),
			acts: true,
		});
		expect(failed?.why).not.toBe(t("agents.account.switchAfterTurn", { name: "Spare" }));
	});

	it("keeps a switch its backend still drives quiet, and one nothing could confirm in the accent", () => {
		const underWay = "account_switch_under_way: The switch is still under way.";
		expect(
			named({ state: "working", queuedSwitch: { targetCredentialId: "acc-spare", lastError: underWay } }),
		).toEqual({
			text: t("agents.account.switchTarget", { name: "Spare" }),
			why: credentialSwitchFailureDescription(underWay),
			acts: false,
		});
		const unconfirmed = "account_switch_unconfirmed: Check the account it runs on before choosing again.";
		expect(
			named({ state: "working", queuedSwitch: { targetCredentialId: "acc-spare", lastError: unconfirmed } }),
		).toEqual({
			text: t("agents.account.switchTarget", { name: "Spare" }),
			why: credentialSwitchFailureDescription(unconfirmed),
			acts: true,
		});
	});

	it("says a switch failed in the account's place for an agent whose login is unknown", () => {
		expect(
			named({
				current: undefined,
				queuedSwitch: { targetCredentialId: "acc-spare", lastError: "no such login" },
			}),
		).toEqual({
			text: t("agents.account.switchFailed"),
			why: t("agents.account.scheduleSwitchFailed", { error: "no such login" }),
			acts: true,
		});
	});

	it("shows a signed-out agent's queued switch in the accent: the person is still needed", () => {
		expect(
			named({ state: "signedOut", queuedSwitch: { targetCredentialId: "acc-spare" } }),
		).toEqual({
			text: t("agents.account.switchTarget", { name: "Spare" }),
			why: t("agents.account.switchAfterTurn", { name: "Spare" }),
			acts: true,
		});
	});

	it("names its own account while recovery moves it to another", () => {
		expect(named({ state: "connecting", recovery: { switchingAccount: true } })).toEqual({
			text: "Work",
			why: "Work · moving",
			acts: false,
		});
	});

	it("says where the agent goes before what is wrong with the account it leaves", () => {
		expect(
			named({
				state: "signedOut",
				recovery: { limitResetsAtMs: RESET },
				queuedSwitch: { targetCredentialId: "acc-spare" },
			})?.text,
		).toBe(t("agents.account.switchTarget", { name: "Spare" }));
	});

	it("names none for an agent whose login is unknown, but still where its switch goes", () => {
		expect(named({ state: "signedOut", current: undefined })).toBeUndefined();
		expect(
			named({ state: "error", current: undefined, recovery: { limitResetsAtMs: RESET } }),
		).toBeUndefined();
		expect(
			named({ current: undefined, queuedSwitch: { targetCredentialId: "acc-spare" } })?.text,
		).toBe(t("agents.account.switchTarget", { name: "Spare" }));
	});
});
