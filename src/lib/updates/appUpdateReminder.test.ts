import { describe, expect, it } from "vitest";
import { convergePersistedAppState } from "@/lib/persistence/persistedAppStateConvergence";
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

describe("the version a person had before", () => {
	const record = (previous: Parameters<typeof planAppReminder>[0], to: string, usedBefore = false) =>
		planAppReminder(previous, to, undefined, now, usedBefore).record;

	it("is the one that ran last, however many versions were skipped", () => {
		expect(record(saved, "0.3.80")).toMatchObject({ version: "0.3.80", since: version, unsaid: true });
	});

	it("is nobody's on a first install, after going back, and unknown to somebody who used Dure before", () => {
		for (const quiet of [record(undefined, version), record(saved, "0.3.76"), record({ ...saved, since: "0.3.70", unsaid: true }, "0.3.76")]) {
			expect(quiet).not.toHaveProperty("since");
			expect(quiet).not.toHaveProperty("unsaid");
		}
		const existing = record(undefined, version, true);
		expect(existing.unsaid).toBe(true);
		expect(existing).not.toHaveProperty("since");
	});

	it("stays where the list begins until the next update, and while nobody was told of this one", () => {
		const told = { ...saved, since: "0.3.70" };
		expect(record(told, version)).toBe(told);
		expect(record({ ...told, firstSeenAt: now + day }, version).since).toBe("0.3.70");
		expect(record(told, next).since).toBe(version);
		expect(record({ ...told, unsaid: true }, next).since).toBe("0.3.70");
	});

	it("is kept with the settings, and damage to it loses nothing else", () => {
		const load = (appUpdateReminder: unknown) =>
			normalizePersistedState({ uiPrefs: { appUpdateReminder } }).uiPrefs.appUpdateReminder;
		const kept = { ...saved, since: "0.3.70", unsaid: true };
		expect(load(JSON.parse(JSON.stringify(kept)))).toEqual(kept);
		expect(load({ ...kept, since: 7, unsaid: "yes" })).toEqual(saved);
	});

	it("survives another window's settings and a restart of both", () => {
		const settings = (uiPrefs: object) => normalizePersistedState({ uiPrefs });
		const base = settings({ appUpdateReminder: saved, minimap: true });
		const main = settings({ appUpdateReminder: record(saved, next), minimap: true });
		const other = settings({ appUpdateReminder: saved, minimap: false });
		for (const [local, remote] of [[main, other], [other, main]]) {
			const { uiPrefs } = convergePersistedAppState(base, local, remote);
			expect(uiPrefs).toMatchObject({ minimap: false, appUpdateReminder: { version: next, since: version, unsaid: true } });
			expect(record(uiPrefs.appUpdateReminder, next)).toBe(uiPrefs.appUpdateReminder);
		}
	});
});
