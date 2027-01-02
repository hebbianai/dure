import { describe, expect, it } from "vitest";
import { convergePersistedAppState } from "@/lib/persistence/persistedAppStateConvergence";
import { normalizePersistedState, persistedSlice } from "@/lib/persistence/persistedAppState";
import { type AppUpdateReminder, normalizeAppUpdateReminder, planAppReminder } from "@/lib/updates/appUpdateReminder";

const day = 86_400_000;
const now = Date.UTC(2026, 11, 27, 23);
const version = "0.3.77";
const next = "0.3.78";
const saved = { version, shownAt: now - day };
const quiet = 10 * 60_000;

describe("the daily Dure reminder", () => {
	it("requires a newer version and a full day after the last showing", () => {
		for (const offer of [undefined, version, "0.3.76", "bad"]) {
			expect(planAppReminder(saved, version, offer, now, quiet).due).toBe(false);
		}
		expect(planAppReminder(saved, version, next, now - 1, quiet).due).toBe(false);
		expect(planAppReminder(saved, version, next, now, quiet).due).toBe(true);
	});

	it("counts from the last showing and not from an update, and stays away while Dure starts", () => {
		for (const before of [undefined, { version: "0.3.76" }, { version: "0.3.76", shownAt: now - day }]) {
			const starting = planAppReminder(before, version, next, now, quiet - 1);
			expect(starting).toMatchObject({ due: false, dueAt: now + 1 });
			expect(planAppReminder(starting.record, version, next, now + 1, quiet).due).toBe(true);
		}
		const updated = planAppReminder({ version: "0.3.76", shownAt: now - 3 * 3_600_000 }, version, next, now, quiet);
		expect(updated).toMatchObject({ due: false, dueAt: now + 21 * 3_600_000 });
	});

	it("comes once a day to somebody who updates every eight hours, across restarts and updates", () => {
		const minute = 60_000;
		const shown: number[] = [];
		let record: AppUpdateReminder | undefined;
		for (let update = 0; update < 18; update++) {
			// Each run restarts once in its middle; a newer Dure is always ready.
			for (const [from, to] of [[0, 240], [240, 480]]) {
				record = normalizeAppUpdateReminder(JSON.parse(JSON.stringify(record ?? null)));
				for (let at = from; at < to; at++) {
					const time = now + (update * 480 + at) * minute;
					const plan = planAppReminder(record, `0.3.${100 + update}`, `0.3.${101 + update}`, time, (at - from) * minute);
					record = plan.record;
					if (!plan.due) continue;
					shown.push(time);
					record = { ...record, shownAt: time };
				}
			}
		}
		expect(shown).toHaveLength(6);
		for (const [index, time] of shown.slice(1).entries()) {
			expect(time - shown[index]).toBeGreaterThanOrEqual(day);
		}
	});

	it("repairs a future time once, so setting the clock back costs at most one day", () => {
		const plan = planAppReminder({ ...saved, shownAt: now + 120 * day }, version, next, now, quiet);
		expect(plan).toMatchObject({ due: false, dueAt: now + day });
		expect(planAppReminder(plan.record, version, next, now + day, quiet).due).toBe(true);
	});

	it("round-trips the record through settings and rejects damage", () => {
		const load = (appUpdateReminder: unknown) => normalizePersistedState({ uiPrefs: { appUpdateReminder } });
		expect(normalizePersistedState(persistedSlice(load(saved))).uiPrefs.appUpdateReminder).toEqual(saved);
		for (const bad of [[], 1, {}, { ...saved, version: "" }, { ...saved, shownAt: -1 },
			{ ...saved, shownAt: "today" }, { ...saved, shownAt: Infinity }]) {
			expect(load(bad).uiPrefs.appUpdateReminder).toBeUndefined();
		}
	});
});

describe("the version a person had before", () => {
	const record = (previous: Parameters<typeof planAppReminder>[0], to: string, usedBefore = false) =>
		planAppReminder(previous, to, undefined, now, quiet, usedBefore).record;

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
		expect(record({ ...told, shownAt: now + day }, version).since).toBe("0.3.70");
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
