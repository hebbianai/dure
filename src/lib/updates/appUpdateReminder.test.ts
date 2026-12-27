import { describe, expect, it } from "vitest";
import { normalizePersistedState, persistedSlice } from "@/lib/persistence/persistedAppState";
import { planAppReminder } from "@/lib/updates/appUpdateReminder";

const day = 86_400_000;
const now = Date.UTC(2026, 11, 27, 23);
const version = "0.3.77";
const next = "0.3.78";
const saved = { version, firstSeenAt: now - 3 * day, shownAt: now - day };

describe("the daily Dure reminder", () => {
	it("starts a day on first run and on any change of the running version, even without an offer", () => {
		for (const previous of [undefined, { ...saved, version: "0.3.76" }]) {
			const { record } = planAppReminder(previous, version, undefined, now);
			expect(record.firstSeenAt).toBe(now);
			expect(planAppReminder(record, version, next, now + day - 1).due).toBe(false);
			expect(planAppReminder(record, version, next, now + day).due).toBe(true);
		}
	});

	it("requires a newer version and a full day after the last showing", () => {
		for (const offer of [undefined, version, "0.3.76", "bad"]) {
			expect(planAppReminder(saved, version, offer, now).due).toBe(false);
		}
		expect(planAppReminder(saved, version, next, now - 1).due).toBe(false);
		expect(planAppReminder(saved, version, next, now).due).toBe(true);
	});

	it("repairs future times once, so setting the clock back costs at most one day", () => {
		const future = now + 120 * day;
		for (const field of ["shownAt", "firstSeenAt"]) {
			const plan = planAppReminder({ ...saved, [field]: future }, version, next, now);
			expect(plan.due).toBe(false);
			expect(plan.dueAt).toBe(now + day);
			expect(planAppReminder(plan.record, version, next, now + day).due).toBe(true);
		}
	});

	it("round-trips the record through settings and rejects damage", () => {
		const load = (appUpdateReminder: unknown) => normalizePersistedState({ uiPrefs: { appUpdateReminder } });
		expect(normalizePersistedState(persistedSlice(load(saved))).uiPrefs.appUpdateReminder).toEqual(saved);
		for (const bad of [[], 1, {}, { ...saved, version: "" }, { ...saved, firstSeenAt: -1 },
			{ ...saved, shownAt: "today" }, { ...saved, shownAt: Infinity }]) {
			expect(load(bad).uiPrefs.appUpdateReminder).toBeUndefined();
		}
	});
});
