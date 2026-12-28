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
});
