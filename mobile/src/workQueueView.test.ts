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
	showQueueDetail,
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
	it.each([
		[
			"en",
			false,
			"Waits for room on Studio (4 of 4 working).",
			"Waits for room on Studio (4 of 4 working). Press Start now, or raise the limit in Settings › Agents on Studio.",
		],
		[
			"en",
			true,
			"Waits for room on Studio (4 of 4 working).",
			"Waits for room on Studio (4 of 4 working). Press Start now, or raise the limit on Studio with `dure runs queue limit`.",
		],
		[
			"ko",
			false,
			"Studio에 자리가 날 때까지 기다립니다(4/4 작업 중).",
			"Studio에 자리가 날 때까지 기다립니다(4/4 작업 중). 지금 시작을 누르거나 Studio의 설정 › 에이전트에서 한도를 늘리세요.",
		],
		[
			"ko",
			true,
			"Studio에 자리가 날 때까지 기다립니다(4/4 작업 중).",
			"Studio에 자리가 날 때까지 기다립니다(4/4 작업 중). 지금 시작을 누르거나 Studio에서 `dure runs queue limit` 명령으로 한도를 늘리세요.",
		],
	] as const)("keeps the short working-limit line in the row and shows next steps in the sheet in %s (server %s)", (language, isServer, expectedRow, expectedSheet) => {
		saveSettingsPreferences({ ...loadSettingsPreferences(), language });
		const entry = makeEntry({ computer: "Studio", isServer });
		const band = document.createElement("div");
		band.append(...renderWorkQueueBand({ entries: [entry], now: 0 }, { open: vi.fn() }));
		const sheet = renderWorkQueueDetailSheet({ entry, now: 0 }, {
			dismiss: vi.fn(),
			startNow: vi.fn(),
			moveUp: vi.fn(),
			moveToFront: vi.fn(),
			takeOut: vi.fn(),
		});
		expect(band.querySelector(".work-queue__reason")?.textContent).toBe(expectedRow);
		expect(sheet.querySelector(".work-queue-sheet__reason")?.textContent).toBe(expectedSheet);
		expect(sheet.querySelector<HTMLButtonElement>('[data-queue-action="startNow"]')?.disabled).toBe(false);
	});

	it("starts folded, remembers opening, and shows an amber dot only while folded with an action-needed start", () => {
		saveSettingsPreferences({ ...loadSettingsPreferences(), language: "en" });
		const open = vi.fn();
		const fold = vi.fn();

		// Calm waiting starts: folded by default with NO amber dot.
		const calmRoot = document.createElement("div");
		calmRoot.append(
			...renderWorkQueueBand(
				{
					entries: [
						makeEntry({ hubId: "a", computer: "MacBook Pro" }, { queueId: "q1", position: 1 }),
						makeEntry(
							{ hubId: "a", computer: "MacBook Pro" },
							{
								queueId: "q2",
								position: 2,
								waitReason: {
									kind: "usage_limit",
									providerId: "claude",
									accountName: "Work",
									resetsAtMs: Date.UTC(2026, 11, 29, 7, 0),
									fromLaunch: false,
								},
							},
						),
					],
					now: Date.UTC(2026, 11, 29, 6, 0),
				},
				{ open, fold },
			),
		);
		const calmHeading = calmRoot.querySelector<HTMLButtonElement>(`[data-group="${QUEUE_FOLD_KEY}"]`)!;
		const calmContent = calmRoot.querySelector<HTMLElement>(`[data-list="${QUEUE_FOLD_KEY}"]`)!;
		expect(calmHeading.getAttribute("aria-expanded")).toBe("false");
		expect(calmContent.hidden).toBe(true);
		expect(calmHeading.querySelector(".work-queue__attention-dot")).toBeNull();

		// Action-needed start (including untrusted folder): folded by default WITH amber dot and VoiceOver label.
		const retryUndo = vi.fn();
		const discardUndo = vi.fn();
		const attentionRoot = document.createElement("div");
		attentionRoot.append(
			...renderWorkQueueBand(
				{
					entries: [
						makeEntry({ hubId: "a", computer: "MacBook Pro" }, { queueId: "q1", position: 1 }),
						makeEntry(
							{ hubId: "b", computer: "Studio" },
							{
								queueId: "q2",
								position: 1,
								title: "Fix CI cache",
								waitReason: {
									kind: "folder_unavailable",
									trustRequired: true,
									fromLaunch: true,
								},
							},
						),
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
			),
		);

		const heading = attentionRoot.querySelector<HTMLButtonElement>(`[data-group="${QUEUE_FOLD_KEY}"]`)!;
		const content = attentionRoot.querySelector<HTMLElement>(`[data-list="${QUEUE_FOLD_KEY}"]`)!;
		expect(heading.getAttribute("aria-expanded")).toBe("false");
		expect(content.hidden).toBe(true);
		expect(heading.textContent).toContain("Waiting in line");
		expect(heading.textContent).toContain("3");
		const dot = heading.querySelector<HTMLElement>(".work-queue__attention-dot")!;
		expect(dot).not.toBeNull();
		expect(dot.getAttribute("role")).toBe("img");
		expect(dot.getAttribute("aria-label")).toBe("Needs your attention");

		// Clicking opens the band, saves departure from default (`true`), hides the folded dot,
		// and shows multi-computer headings plus the amber folder-trust sentence.
		heading.click();
		expect(heading.getAttribute("aria-expanded")).toBe("true");
		expect(content.hidden).toBe(false);
		expect(heading.querySelector(".work-queue__attention-dot")).toBeNull();
		expect(fold).toHaveBeenCalledWith(QUEUE_FOLD_KEY, true);

		const places = [...attentionRoot.querySelectorAll(".work-queue__place")].map((el) => el.textContent);
		expect(places).toEqual(["MacBook Pro", "Studio"]);
		const trustRow = attentionRoot.querySelector('[data-queue-open="q2"]')!;
		expect(trustRow.querySelector(".work-queue__reason--warn")).not.toBeNull();

		attentionRoot.querySelector<HTMLButtonElement>('[data-queue-open="q2"]')!.click();
		expect(open).toHaveBeenCalledWith(phoneQueueKey("b", "q2"));
		attentionRoot.querySelector<HTMLButtonElement>('[data-undo-retry="undo-1"]')!.click();
		expect(retryUndo).toHaveBeenCalledWith("undo-1");
		attentionRoot.querySelector<HTMLButtonElement>('[data-undo-discard="undo-1"]')!.click();
		expect(discardUndo).toHaveBeenCalledWith("undo-1");

		// Folding back clears the departure (`false`) and restores the amber dot.
		heading.click();
		expect(heading.getAttribute("aria-expanded")).toBe("false");
		expect(heading.querySelector(".work-queue__attention-dot")).not.toBeNull();
		expect(fold).toHaveBeenLastCalledWith(QUEUE_FOLD_KEY, false);

		// A saved departure in `folded` starts the band open on the next render.
		const rememberedRoot = document.createElement("div");
		rememberedRoot.append(
			...renderWorkQueueBand(
				{
					entries: [makeEntry()],
					now: Date.UTC(2026, 11, 29, 6, 0),
					folded: new Set([QUEUE_FOLD_KEY]),
				},
				{ open },
			),
		);
		expect(
			rememberedRoot
				.querySelector<HTMLButtonElement>(`[data-group="${QUEUE_FOLD_KEY}"]`)!
				.getAttribute("aria-expanded"),
		).toBe("true");
	});

	it("renders detail sheet with position, full note, setup facts, and truthful button styles", () => {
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

		// Usage limit disables Start now and gives it the outline style rather than a loud solid block.
		const startLimit = sheet.querySelector<HTMLButtonElement>('[data-queue-action="startNow"]')!;
		expect(startLimit.disabled).toBe(true);
		expect(startLimit.classList.contains("pair-button--outline")).toBe(true);
		expect(startLimit.classList.contains("pair-button--solid")).toBe(false);

		const moveUp = sheet.querySelector<HTMLButtonElement>('[data-queue-action="moveUp"]')!;
		expect(moveUp.disabled).toBe(false);
		expect(sheet.querySelector('[data-queue-action="moveToFront"]')).toBeNull();
		moveUp.click();
		expect(actions.moveUp).toHaveBeenCalledWith(entry);

		// At #1 with a startable item, Start now is solid and enabled; Move buttons are omitted.
		const firstSheet = renderWorkQueueDetailSheet(
			{ entry: makeEntry({ computer: "Studio" }, { position: 1 }), now: Date.UTC(2026, 11, 29, 6, 0) },
			actions,
		);
		const startReady = firstSheet.querySelector<HTMLButtonElement>('[data-queue-action="startNow"]')!;
		expect(startReady.disabled).toBe(false);
		expect(startReady.classList.contains("pair-button--solid")).toBe(true);
		expect(firstSheet.querySelector('[data-queue-action="moveUp"]')).toBeNull();
		expect(firstSheet.querySelector('[data-queue-action="moveToFront"]')).toBeNull();

		// At #3 on an unreachable computer, Start now falls back to outline and every action is disabled.
		const awaySheet = renderWorkQueueDetailSheet(
			{
				entry: makeEntry({ computer: "Studio", reachable: false }, { position: 3 }),
				now: Date.UTC(2026, 11, 29, 6, 0),
			},
			actions,
		);
		expect(
			awaySheet
				.querySelector<HTMLButtonElement>('[data-queue-action="startNow"]')!
				.classList.contains("pair-button--outline"),
		).toBe(true);
		for (const action of ["startNow", "moveUp", "moveToFront", "takeOut"]) {
			expect(awaySheet.querySelector<HTMLButtonElement>(`[data-queue-action="${action}"]`)!.disabled).toBe(true);
		}
		expect(awaySheet.textContent).toContain("Can't reach Studio.");
	});

	it("leaves an open detail sheet untouched when nothing shown changed and preserves scroll when updated", () => {
		saveSettingsPreferences({ ...loadSettingsPreferences(), language: "en" });
		const view = document.createElement("div");
		const baseNow = Date.UTC(2026, 11, 29, 6, 0);
		let entry = makeEntry({ computer: "Studio" }, { position: 3, notePreview: "Short preview" });
		let detail: { note: string } | undefined = { note: "Long task body\n".repeat(40) };
		let open = true;
		const closeDetail = vi.fn(() => {
			open = false;
		});
		const queue = {
			openDetailModel: () =>
				open
					? {
							entry: { ...entry, item: { ...entry.item } },
							detail: detail ? { ...entry.item, note: detail.note } : undefined,
							loading: false,
						}
					: undefined,
			closeDetail,
			startNow: vi.fn(async () => true),
			reorder: vi.fn(async () => true),
			remove: vi.fn(async () => true),
		};
		const back = vi.fn((dismiss: () => void) => dismiss);

		// First mount and scroll down as the person reads a long task.
		showQueueDetail(view, queue, back, baseNow);
		const sheet = view.querySelector<HTMLElement>(".work-queue-sheet")!;
		const panel = sheet.querySelector<HTMLElement>(".sheet__panel")!;
		const note = sheet.querySelector<HTMLElement>(".work-queue-sheet__note")!;
		panel.scrollTop = 260;

		// Unchanged list poll: sheet DOM is left completely untouched and scroll stays at 260.
		showQueueDetail(view, queue, back, baseNow + 2_000);
		expect(view.querySelector(".work-queue-sheet")).toBe(sheet);
		expect(view.querySelector(".work-queue-sheet .sheet__panel")).toBe(panel);
		expect(view.querySelector(".work-queue-sheet__note")).toBe(note);
		expect(panel.scrollTop).toBe(260);
		expect(back).toHaveBeenCalledTimes(2);

		// Live update changes position (#3 -> #2): content updates in place and scroll stays at 260.
		entry = makeEntry({ computer: "Studio" }, { position: 2, notePreview: "Short preview" });
		showQueueDetail(view, queue, back, baseNow + 4_000);
		expect(view.querySelector(".work-queue-sheet")).toBe(sheet);
		expect(sheet.querySelector(".work-queue-sheet__meta")!.textContent).toContain("#2 in line on Studio");
		expect(sheet.querySelector('[data-queue-action="moveToFront"]')).toBeNull();
		expect(panel.scrollTop).toBe(260);

		// Switching to a different waiting item resets scroll to 0.
		entry = makeEntry({ computer: "Studio" }, { queueId: "queue-2", position: 1, title: "Another task" });
		detail = { note: "Different task body" };
		showQueueDetail(view, queue, back, baseNow + 6_000);
		expect(sheet.querySelector(".sheet__title")!.textContent).toBe("Another task");
		expect(panel.scrollTop).toBe(0);

		// Closing removes the sheet cleanly.
		open = false;
		showQueueDetail(view, queue, back, baseNow + 8_000);
		expect(view.querySelector(".work-queue-sheet")).toBeNull();
	});

	it("renders actionable Undo button with inner pill inside mobile toast and stops click bubbling", () => {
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
		const button = toast.querySelector<HTMLButtonElement>(".toast__action")!;
		expect(button.querySelector(".toast__action-pill")!.textContent).toBe("Undo");
		button.click();
		expect(dismiss).toHaveBeenCalledTimes(1);
		expect(run).toHaveBeenCalledTimes(1);
	});
});
