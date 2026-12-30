import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { compactDuration } from "@/lib/ui/moment";
import { PROVIDERS } from "@/types";
import { startNote, startNoteReset } from "./startPlaceNotice";
import { launchProviderNote, providerRoomLabel } from "./launchProviderNotice";

const provider = "codex" as const;
const label = t("work.new.providerLogin", { label: PROVIDERS[provider].label, account: "Work" });
const notice = {
	reason: "room", leftPercent: 77, window: "weekly" as const, accountName: "Work",
	resetsAtMs: Date.now() + 49 * 3_600_000,
};

describe("the Auto start receipt", () => {
	it("gives the chosen service, account, window and remaining time in one line", () => {
		const note = launchProviderNote({ provider, notice }, false);
		expect(note.text).toBe(t("work.new.providerReset", {
			label, room: t("work.new.providerWeek", { left: 77 }), time: compactDuration([[2, "day"]]),
		}));
		expect(note.suggestion).toBeUndefined();
		expect(launchProviderNote({ provider, notice }, true).text).toBe(t("work.new.providerPicked", { label }));
	});
	it("omits the usage figure on an only-login answer or when the reading is missing", () => {
		expect(providerRoomLabel({ provider, notice: { ...notice, reason: "only_login" } })).toBeUndefined();
		expect(providerRoomLabel({ provider, notice: { reason: "room" } })).toBeUndefined();
	});
	it("needs no reset clock for a receipt with no known time", () => {
		const providerNotice = { provider, notice: { ...notice, resetsAtMs: null } };
		expect(startNoteReset({ providerNotice })).toBeUndefined();
		expect(startNote({ providerNotice }, false, false)).toEqual(launchProviderNote(providerNotice, false));
		expect(startNoteReset({ providerNotice: { provider, notice } })).toBe(notice.resetsAtMs);
	});
	it("does not claim room for the only login, and says when a check was inconclusive", () => {
		expect(launchProviderNote({ provider, notice: { reason: "only_login" } }, false).text)
			.toBe(t("work.new.providerOnly", { label: PROVIDERS[provider].label }));
		const partial = launchProviderNote({ provider, notice: { ...notice, window: "5h", leftOut: [
			{ providerId: "claude", executionProfile: { kind: "provider_default" }, reason: "unconfirmed" },
		] } }, false);
		expect(partial.text).toContain(t("work.new.providerFive", { left: 77 }));
		expect(partial.text).toContain(t("work.new.providerSkipped"));
	});
});
