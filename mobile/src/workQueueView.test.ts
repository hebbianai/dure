// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { loadSettingsPreferences, saveSettingsPreferences } from "./settingsPreferences";
import { renderToast } from "./toast";
import {
	phoneQueueKey,
	QUEUE_FOLD_KEY,
	type PhoneQueuedEntry,
	type PhoneQueuedStartSummary,
} from "./workQueue";
import {
	renderWorkQueueBand,
	renderWorkQueueDetailSheet,
} from "./workQueueView";

function makeItem(
	overrides: Partial<PhoneQueuedStartSummary> = {},
): PhoneQueuedStartSummary {
	return {
		queueId: "queue-1",
		idempotencyKey: "key-1",
		position: 1,
		title: "Audit invoice exports",
		projectName: "Billing",
		providerId: "claude",
		accountName: "Work",
		model: "claude-sonnet-4-5",
		effort: "medium",
		permissionMode: "require_approvals",
		notePreview: "Check invoice export edge cases",
		createdAtMs: Date.UTC(2026, 11, 29, 5, 12),
		updatedAtMs: Date.UTC(2026, 11, 29, 5, 12),
		waitReason: {
			kind: "computer_busy",
			workingAgents: 4,
			maxWorking: 4,
			loadCritical: false,
			memoryCritical: false,
		},
		canStartNow: true,
		unreadable: false,
		...overrides,
	};
}

function makeEntry(
	overrides: Partial<PhoneQueuedEntry> = {},
	itemOverrides: Partial<PhoneQueuedStartSummary> = {},
): PhoneQueuedEntry {
	const item = makeItem(itemOverrides);
	const hubId = overrides.hubId ?? "hub-mac";
	return {
		key: phoneQueueKey(hubId, item.queueId),
		hubId,
		computer: overrides.computer ?? "MacBook Pro",
		reachable: overrides.reachable ?? true,
		item,
		...overrides,
	};
}

afterEach(() => {
	saveSettingsPreferences({ ...loadSettingsPreferences(), language: "en" });
});

describe("workQueueView", () => {
	it("renders collapsible band with multi-computer sub-headings and pending Undo recovery", () => {
		saveSettingsPreferences({ ...loadSettingsPreferences(), language: "en" });
		const open = vi.fn();
		const fold = vi.fn();
		const retryUndo = vi.fn();
		const discardUndo = vi.fn();
		const nodes = renderWorkQueueBand(
			{
				entries: [
					makeEntry({ hubId: "a", computer: "MacBook Pro" }, { queueId: "q1", position: 1 }),
					makeEntry({ hubId: "b", computer: "Studio" }, { queueId: "q2", position: 1, title: "Fix CI cache" }),
				],
				pendingUndos: [
					{
						id: "undo-1",
						hubId: "a",
						computer: "MacBook Pro",
						title: "Release draft",
						undoToken: "tok-1",
						error: "Can't reach MacBook Pro. Try again.",
					},
				],
				now: Date.UTC(2026, 11, 29, 6, 0),
			},
			{ open, fold, retryUndo, discardUndo },
		);
		const root = document.createElement("div");
		root.append(...nodes);

		const heading = root.querySelector<HTMLButtonElement>(`[data-group="${QUEUE_FOLD_KEY}"]`)!;
		expect(heading.getAttribute("aria-expanded")).toBe("true");
		expect(heading.textContent).toContain("Waiting in line");
		expect(heading.textContent).toContain("3");

		const places = [...root.querySelectorAll(".work-queue__place")].map((el) => el.textContent);
		expect(places).toEqual(["MacBook Pro", "Studio"]);

		root.querySelector<HTMLButtonElement>('[data-queue-open="q2"]')!.click();
		expect(open).toHaveBeenCalledWith(phoneQueueKey("b", "q2"));

		root.querySelector<HTMLButtonElement>('[data-undo-retry="undo-1"]')!.click();
		expect(retryUndo).toHaveBeenCalledWith("undo-1");
		root.querySelector<HTMLButtonElement>('[data-undo-discard="undo-1"]')!.click();
		expect(discardUndo).toHaveBeenCalledWith("undo-1");

		heading.click();
		expect(heading.getAttribute("aria-expanded")).toBe("false");
		expect(fold).toHaveBeenCalledWith(QUEUE_FOLD_KEY, true);
	});

	it("renders detail sheet with position, full note, setup facts, and truthful button states", () => {
		saveSettingsPreferences({ ...loadSettingsPreferences(), language: "en" });
		const actions = {
			dismiss: vi.fn(),
			startNow: vi.fn(),
			moveUp: vi.fn(),
			moveToFront: vi.fn(),
			takeOut: vi.fn(),
		};
		const entry = makeEntry(
			{ computer: "Studio" },
			{
				position: 2,
				waitReason: {
					kind: "usage_limit",
					providerId: "claude",
					accountName: "Work",
					resetsAtMs: Date.UTC(2026, 11, 29, 7, 0),
					fromLaunch: false,
				},
			},
		);
		const sheet = renderWorkQueueDetailSheet(
			{
				entry,
				detail: { ...entry.item, note: "Full multi-line task\nwith details." },
				now: Date.UTC(2026, 11, 29, 6, 0),
			},
			actions,
		);
		expect(sheet.querySelector(".work-queue-sheet__meta")!.textContent).toContain("#2 in line on Studio");
		expect(sheet.querySelector(".work-queue-sheet__note")!.textContent).toBe("Full multi-line task\nwith details.");

		// Usage limit disables Start now; at #2 Move up is enabled and Move to front is omitted (same effect).
		expect(sheet.querySelector<HTMLButtonElement>('[data-queue-action="startNow"]')!.disabled).toBe(true);
		const moveUp = sheet.querySelector<HTMLButtonElement>('[data-queue-action="moveUp"]')!;
		expect(moveUp.disabled).toBe(false);
		expect(sheet.querySelector('[data-queue-action="moveToFront"]')).toBeNull();
		moveUp.click();
		expect(actions.moveUp).toHaveBeenCalledWith(entry);

		// At #1, neither Move up nor Move to front is shown.
		const firstSheet = renderWorkQueueDetailSheet(
			{ entry: makeEntry({ computer: "Studio" }, { position: 1 }), now: Date.UTC(2026, 11, 29, 6, 0) },
			actions,
		);
		expect(firstSheet.querySelector('[data-queue-action="moveUp"]')).toBeNull();
		expect(firstSheet.querySelector('[data-queue-action="moveToFront"]')).toBeNull();

		// At #3, both Move up and Move to front appear; unreachable computer disables every action.
		const awaySheet = renderWorkQueueDetailSheet(
			{
				entry: makeEntry({ computer: "Studio", reachable: false }, { position: 3 }),
				now: Date.UTC(2026, 11, 29, 6, 0),
			},
			actions,
		);
		for (const action of ["startNow", "moveUp", "moveToFront", "takeOut"]) {
			expect(awaySheet.querySelector<HTMLButtonElement>(`[data-queue-action="${action}"]`)!.disabled).toBe(true);
		}
		expect(awaySheet.textContent).toContain("Can't reach Studio.");
	});

	it("renders actionable Undo button inside mobile toast and stops click bubbling", () => {
		const dismiss = vi.fn();
		const run = vi.fn();
		const toast = renderToast(
			{
				tone: "neutral",
				title: "Taken out of line: Audit invoice exports",
				action: { label: "Undo", run },
			},
			{ dismiss },
		);
		toast.querySelector<HTMLButtonElement>(".toast__action")!.click();
		expect(dismiss).toHaveBeenCalledTimes(1);
		expect(run).toHaveBeenCalledTimes(1);
	});
});
