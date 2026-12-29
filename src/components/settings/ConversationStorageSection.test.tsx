// @vitest-environment jsdom

import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	inspect: vi.fn(),
	remove: vi.fn(),
	revealItemInDir: vi.fn(async (_path: string) => {}),
}));

vi.mock("@tauri-apps/plugin-opener", () => ({
	revealItemInDir: (path: string) => mocks.revealItemInDir(path),
}));
vi.mock("@/lib/ipc/dureStorage", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureStorage")>()),
	inspectConversationStorage: (options: {
		mode: "cached" | "measure";
		timeLimitMs?: number;
	}) => mocks.inspect(options),
	removeProjectOldConversations: (options: {
		projectId: string;
		measuredAtMs: number;
		expectedConversations: number;
		providers: readonly string[];
		removeTimeLimitMs?: number;
		timeLimitMs?: number;
	}) => mocks.remove(options),
}));

import { ConversationStorageSection } from "@/components/settings/ConversationStorageSection";
import { setLang } from "@/lib/i18n";
import type { ConversationStorageReport } from "@/lib/ipc/dureStorage";
import { resetConversationStorageStoreForTest } from "@/lib/settings/conversationStorageStore";

const GIB = 1024 ** 3;

function report(
	overrides: Partial<ConversationStorageReport> = {},
): ConversationStorageReport {
	return {
		schemaVersion: 1,
		oldCutoffDays: 14,
		retention: {
			claude: {
				present: true,
				cleanupPeriodDays: 30,
				isDefault: true,
				settingsPath: "/tmp/qa-home/.claude/settings.json",
			},
			gemini: {
				present: false,
				enabled: true,
				maxAge: "30d",
				settingsPath: null,
			},
		},
		snapshot: {
			schemaVersion: 1,
			measuredAtMs: Date.now() - 10 * 60_000,
			stoppedEarly: false,
			elapsedMs: 1_200,
			totalBytes: 45 * GIB,
			fileCount: 1_240,
			oldBytes: 32 * GIB,
			oldConversationCount: 18,
			helperBytes: 12 * GIB,
			projects: [
				{
					projectId: "dure",
					displayName: "dure",
					totalBytes: 41 * GIB,
					fileCount: 300,
					oldBytes: 30 * GIB,
					oldConversationCount: 16,
					helperBytes: 12 * GIB,
					providers: [
						{
							provider: "claude",
							totalBytes: 38 * GIB,
							fileCount: 280,
							oldBytes: 28 * GIB,
							oldConversationCount: 15,
							helperBytes: 12 * GIB,
						},
						{
							provider: "codex",
							totalBytes: 3 * GIB,
							fileCount: 20,
							oldBytes: 2 * GIB,
							oldConversationCount: 1,
							helperBytes: 0,
						},
					],
				},
			],
			other: {
				totalBytes: 4 * GIB,
				fileCount: 20,
				oldBytes: 2 * GIB,
				oldConversationCount: 2,
				helperBytes: 0,
				providers: [
					{
						provider: "antigravity",
						totalBytes: 4 * GIB,
						fileCount: 20,
						oldBytes: 2 * GIB,
						oldConversationCount: 2,
						helperBytes: 0,
					},
				],
			},
			providersWithoutCleanup: ["codex", "antigravity"],
		},
		...overrides,
	};
}

beforeEach(() => {
	setLang("en");
	resetConversationStorageStoreForTest();
});

afterEach(() => {
	cleanup();
	resetConversationStorageStoreForTest();
	mocks.inspect.mockReset();
	mocks.remove.mockReset();
	mocks.revealItemInDir.mockClear();
	setLang("ko");
});

describe("ConversationStorageSection", () => {
	it("shows a fresh cached snapshot without starting a walk, and reveals settings.json", async () => {
		mocks.inspect.mockResolvedValueOnce(report());
		render(<ConversationStorageSection />);

		expect(
			await screen.findByText(
				"45 GB in 1,240 files · 32 GB from agents that ended more than 14 days ago · 12 GB in helpers",
			),
		).toBeTruthy();
		expect(mocks.inspect).toHaveBeenCalledTimes(1);
		expect(mocks.inspect).toHaveBeenCalledWith({ mode: "cached" });

		// Single row per project with · fragments; Other folders last with subtitle.
		expect(
			screen.getByText(
				(_, node) =>
					node?.tagName === "P" &&
					node.textContent ===
						"dure · 41 GB · 30 GB old · Claude Code 38 GB, Codex 3 GB",
			),
		).toBeTruthy();
		expect(
			screen.getByText(
				(_, node) =>
					node?.tagName === "P" &&
					node.textContent === "Other folders · 4 GB · 2 GB old",
			),
		).toBeTruthy();
		expect(
			screen.getByText("Outside your projects, or started outside Dure"),
		).toBeTruthy();

		// Provider retention copy and button.
		expect(
			screen.getByText(
				"Claude Code removes its conversations after 30 days by itself.",
			),
		).toBeTruthy();
		expect(
			screen.getByText(
				"Codex and Antigravity keep conversations until they're removed.",
			),
		).toBeTruthy();
		fireEvent.click(
			screen.getByRole("button", {
				name: "Show settings.json (cleanupPeriodDays)",
			}),
		);
		expect(mocks.revealItemInDir).toHaveBeenCalledWith(
			"/tmp/qa-home/.claude/settings.json",
		);
	});

	it("starts one bounded measurement automatically when there is no snapshot yet", async () => {
		mocks.inspect
			.mockResolvedValueOnce(report({ snapshot: null }))
			.mockResolvedValueOnce(report());
		render(<ConversationStorageSection />);

		await waitFor(() => expect(mocks.inspect).toHaveBeenCalledTimes(2));
		expect(mocks.inspect).toHaveBeenNthCalledWith(1, { mode: "cached" });
		expect(mocks.inspect).toHaveBeenNthCalledWith(2, {
			mode: "measure",
			timeLimitMs: 30_000,
		});
		expect(
			await screen.findByText(
				"45 GB in 1,240 files · 32 GB from agents that ended more than 14 days ago · 12 GB in helpers",
			),
		).toBeTruthy();
	});

	it("starts a measurement automatically when the cached snapshot is older than a day", async () => {
		const stale = report();
		const staleSnapshot = {
			...stale.snapshot!,
			measuredAtMs: Date.now() - 25 * 60 * 60 * 1000,
		};
		mocks.inspect
			.mockResolvedValueOnce({ ...stale, snapshot: staleSnapshot })
			.mockResolvedValueOnce(report());
		render(<ConversationStorageSection />);

		await waitFor(() => expect(mocks.inspect).toHaveBeenCalledTimes(2));
		expect(mocks.inspect).toHaveBeenNthCalledWith(2, {
			mode: "measure",
			timeLimitMs: 30_000,
		});
	});

	it("renders stopped-early as one summary line with stop time in age, Gemini age in words, and disabled Claude persistence", async () => {
		const partial = report({
			retention: {
				claude: {
					present: true,
					cleanupPeriodDays: 0,
					isDefault: false,
					settingsPath: "/tmp/qa-home/.claude/settings.json",
				},
				gemini: {
					present: true,
					enabled: true,
					maxAge: "7d",
					settingsPath: "/tmp/qa-home/.gemini/settings.json",
				},
			},
			snapshot: {
				schemaVersion: 1,
				measuredAtMs: Date.now(),
				stoppedEarly: true,
				elapsedMs: 30_000,
				totalBytes: 18 * GIB,
				fileCount: 90,
				oldBytes: 0,
				oldConversationCount: 0,
				helperBytes: 0,
				projects: [],
				other: null,
				providersWithoutCleanup: [],
			},
		});
		mocks.inspect.mockResolvedValueOnce(partial);
		render(<ConversationStorageSection />);

		expect(await screen.findByText("At least 18 GB in 90 files")).toBeTruthy();
		expect(
			screen.getByText("Measured just now · stopped after 30 seconds"),
		).toBeTruthy();
		expect(
			screen.getByText("Claude Code is set not to keep conversations."),
		).toBeTruthy();
		expect(
			screen.getByText(
				"Gemini CLI removes its conversations after 7 days by itself.",
			),
		).toBeTruthy();
	});

	it("omits an unreadable Gemini maxAge and formats failures as one sentence with refresh guidance", async () => {
		mocks.inspect.mockRejectedValueOnce(new Error("storage_busy"));
		render(<ConversationStorageSection />);

		expect(
			await screen.findByText(
				"Couldn't measure conversations. Refresh to try again: storage_busy",
			),
		).toBeTruthy();

		cleanup();
		resetConversationStorageStoreForTest();
		mocks.inspect.mockResolvedValueOnce(
			report({
				retention: {
					claude: {
						present: false,
						cleanupPeriodDays: 30,
						isDefault: true,
						settingsPath: null,
					},
					gemini: {
						present: true,
						enabled: true,
						maxAge: "unreadable",
						settingsPath: "/tmp/qa-home/.gemini/settings.json",
					},
				},
			}),
		);
		render(<ConversationStorageSection />);
		await screen.findByText(/45 GB in 1,240 files/);
		expect(screen.queryByText(/Gemini CLI removes/)).toBeNull();
	});

	it("confirms per-project removal with the approved warning, binds the request to the shown measurement, never offers Other folders, and reports freed and kept counts", async () => {
		const initial = report();
		mocks.inspect.mockResolvedValueOnce(initial);
		const afterReport = report({
			snapshot: {
				...initial.snapshot!,
				totalBytes: 15 * GIB,
				fileCount: 140,
				oldBytes: 2 * GIB,
				oldConversationCount: 2,
				helperBytes: 0,
				projects: [
					{
						projectId: "dure",
						displayName: "dure",
						totalBytes: 11 * GIB,
						fileCount: 120,
						oldBytes: 0,
						oldConversationCount: 0,
						helperBytes: 0,
						providers: [
							{
								provider: "claude",
								totalBytes: 10 * GIB,
								fileCount: 110,
								oldBytes: 0,
								oldConversationCount: 0,
								helperBytes: 0,
							},
							{
								provider: "codex",
								totalBytes: 1 * GIB,
								fileCount: 10,
								oldBytes: 0,
								oldConversationCount: 0,
								helperBytes: 0,
							},
						],
					},
				],
			},
		});
		mocks.remove.mockResolvedValueOnce({
			schemaVersion: 1,
			projectId: "dure",
			removedConversations: 15,
			removedFiles: 180,
			freedBytes: 30 * GIB,
			keptConversations: 1,
			remainingConversations: 0,
			unverifiedTerminals: false,
			failedConversations: 0,
			errors: [],
			report: afterReport,
		});

		render(<ConversationStorageSection />);

		// Only the registered project with old conversations gets a Remove button; Other folders does not.
		const removeButtons = await screen.findAllByRole("button", {
			name: /Remove old ·/,
		});
		expect(removeButtons).toHaveLength(1);
		expect(removeButtons[0].textContent).toBe("Remove old · 30 GB");

		fireEvent.click(removeButtons[0]);
		const confirmDialog = screen.getByRole("alertdialog");
		expect(confirmDialog.textContent).toContain(
			"Remove 16 old conversations from dure and free 30 GB? They can't be opened in History or resumed any more, in Dure or in Claude Code and Codex.",
		);

		// Cancel closes confirmation without deleting.
		fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
		expect(screen.queryByRole("alertdialog")).toBeNull();
		expect(mocks.remove).not.toHaveBeenCalled();

		// Confirm removes and sends the exact measurement timestamp, count, and providers.
		fireEvent.click(
			screen.getByRole("button", { name: "Remove old · 30 GB" }),
		);
		fireEvent.click(screen.getByRole("button", { name: "Remove" }));

		await waitFor(() =>
			expect(mocks.remove).toHaveBeenCalledWith({
				projectId: "dure",
				measuredAtMs: initial.snapshot!.measuredAtMs,
				expectedConversations: 16,
				providers: ["claude", "codex"],
				removeTimeLimitMs: 20_000,
				timeLimitMs: 12_000,
			}),
		);
		expect(
			await screen.findByText(
				"Removed 15 old conversations from dure and freed 30 GB.",
			),
		).toBeTruthy();
		expect(
			screen.getByText(
				"1 conversation was kept because it is in use or changed recently.",
			),
		).toBeTruthy();
		expect(screen.queryByRole("button", { name: /Remove old ·/ })).toBeNull();
	});

	it("uses singular confirmation wording naming only providers that have old conversations, and preserves snapshot on error", async () => {
		const single = report({
			snapshot: {
				...report().snapshot!,
				projects: [
					{
						projectId: "dure",
						displayName: "dure",
						totalBytes: 4 * GIB,
						fileCount: 30,
						oldBytes: 1 * GIB,
						oldConversationCount: 1,
						helperBytes: 0,
						providers: [
							{
								provider: "claude",
								totalBytes: 3 * GIB,
								fileCount: 20,
								oldBytes: 1 * GIB,
								oldConversationCount: 1,
								helperBytes: 0,
							},
							{
								provider: "codex",
								totalBytes: 1 * GIB,
								fileCount: 10,
								oldBytes: 0,
								oldConversationCount: 0,
								helperBytes: 0,
							},
						],
					},
				],
				other: null,
			},
		});
		mocks.inspect.mockResolvedValueOnce(single);
		mocks.remove.mockRejectedValueOnce(new Error("storage_busy"));

		render(<ConversationStorageSection />);
		fireEvent.click(
			await screen.findByRole("button", { name: "Remove old · 1 GB" }),
		);
		expect(screen.getByRole("alertdialog").textContent).toContain(
			"Remove 1 old conversation from dure and free 1 GB? It can't be opened in History or resumed any more, in Dure or in Claude Code.",
		);

		fireEvent.click(screen.getByRole("button", { name: "Remove" }));
		await waitFor(() =>
			expect(mocks.remove).toHaveBeenCalledWith({
				projectId: "dure",
				measuredAtMs: single.snapshot!.measuredAtMs,
				expectedConversations: 1,
				providers: ["claude"],
				removeTimeLimitMs: 20_000,
				timeLimitMs: 12_000,
			}),
		);
		expect(
			await screen.findByText("Couldn't remove old conversations: storage_busy"),
		).toBeTruthy();
		// Snapshot remains visible after error.
		expect(
			screen.getByRole("button", { name: "Remove old · 1 GB" }),
		).toBeTruthy();
	});

	it("offers no removal button when a measurement stopped early even if old bytes were found", async () => {
		const stopped = report({
			snapshot: {
				...report().snapshot!,
				stoppedEarly: true,
			},
		});
		mocks.inspect.mockResolvedValueOnce(stopped);
		render(<ConversationStorageSection />);

		expect(await screen.findByText(/At least 45 GB/)).toBeTruthy();
		expect(screen.queryByRole("button", { name: /Remove old ·/ })).toBeNull();
	});

	it("reports remaining count when removal stops early between two conversations", async () => {
		const initial = report();
		mocks.inspect.mockResolvedValueOnce(initial);
		mocks.remove.mockResolvedValueOnce({
			schemaVersion: 1,
			projectId: "dure",
			removedConversations: 13,
			removedFiles: 120,
			freedBytes: 24 * GIB,
			keptConversations: 0,
			remainingConversations: 3,
			unverifiedTerminals: false,
			failedConversations: 0,
			errors: [],
			report: initial,
		});

		render(<ConversationStorageSection />);
		fireEvent.click(
			await screen.findByRole("button", { name: "Remove old · 30 GB" }),
		);
		fireEvent.click(screen.getByRole("button", { name: "Remove" }));

		expect(
			await screen.findByText(
				"Removed 13 old conversations from dure and freed 24 GB.",
			),
		).toBeTruthy();
		expect(
			screen.getByText(
				"Stopped before the end, with 3 old conversations left. Remove old again to go on.",
			),
		).toBeTruthy();
	});

	it("shows partial removal progress, remaining count, and the error when removal stops after a mid-removal failure", async () => {
		const initial = report();
		mocks.inspect.mockResolvedValueOnce(initial);
		mocks.remove.mockResolvedValueOnce({
			schemaVersion: 1,
			projectId: "dure",
			removedConversations: 1,
			removedFiles: 4,
			freedBytes: 2 * GIB,
			keptConversations: 0,
			remainingConversations: 15,
			unverifiedTerminals: false,
			failedConversations: 0,
			errors: ["live Hmux sessions could not be read"],
			report: { ...initial, snapshot: null },
		});

		render(<ConversationStorageSection />);
		fireEvent.click(
			await screen.findByRole("button", { name: "Remove old · 30 GB" }),
		);
		fireEvent.click(screen.getByRole("button", { name: "Remove" }));

		expect(
			await screen.findByText(
				"Removed 1 old conversation from dure and freed 2 GB.",
			),
		).toBeTruthy();
		expect(
			screen.getByText(
				"Stopped before the end, with 15 old conversations left. Remove old again to go on.",
			),
		).toBeTruthy();
		expect(
			screen.getByText(
				"Couldn't remove old conversations: live Hmux sessions could not be read",
			),
		).toBeTruthy();
	});

	it("states truthfully that Dure couldn't check every running terminal when nothing was removed", async () => {
		const initial = report();
		mocks.inspect.mockResolvedValueOnce(initial);
		mocks.remove.mockResolvedValueOnce({
			schemaVersion: 1,
			projectId: "dure",
			removedConversations: 0,
			removedFiles: 0,
			freedBytes: 0,
			keptConversations: 0,
			remainingConversations: 0,
			unverifiedTerminals: true,
			failedConversations: 0,
			errors: [],
			report: initial,
		});

		render(<ConversationStorageSection />);
		fireEvent.click(
			await screen.findByRole("button", { name: "Remove old · 30 GB" }),
		);
		fireEvent.click(screen.getByRole("button", { name: "Remove" }));

		expect(
			await screen.findByText(
				"Dure couldn't check every running terminal, so nothing was removed. Try again in a moment.",
			),
		).toBeTruthy();
		expect(screen.queryByText(/in use or changed recently/)).toBeNull();
		expect(screen.queryByText(/No old conversations remained/)).toBeNull();
	});

	it("hides removal controls on Windows where local desktop peer verification is unavailable", async () => {
		const originalPlatform = Object.getOwnPropertyDescriptor(
			navigator,
			"platform",
		);
		const originalUserAgent = Object.getOwnPropertyDescriptor(
			navigator,
			"userAgent",
		);
		Object.defineProperty(navigator, "platform", {
			configurable: true,
			value: "Win32",
		});
		Object.defineProperty(navigator, "userAgent", {
			configurable: true,
			value: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
		});
		try {
			mocks.inspect.mockResolvedValueOnce(report());
			render(<ConversationStorageSection />);
			expect(await screen.findByText(/45 GB in 1,240 files/)).toBeTruthy();
			expect(
				screen.queryByRole("button", { name: /Remove old ·/ }),
			).toBeNull();
		} finally {
			if (originalPlatform) {
				Object.defineProperty(navigator, "platform", originalPlatform);
			} else {
				delete (navigator as unknown as { platform?: unknown }).platform;
			}
			if (originalUserAgent) {
				Object.defineProperty(navigator, "userAgent", originalUserAgent);
			} else {
				delete (navigator as unknown as { userAgent?: unknown }).userAgent;
			}
		}
	});
});
