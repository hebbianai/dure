import { afterEach, describe, expect, it } from "vitest";
import { renderHomeScreen } from "./censusView";
import { renderComputerListScreen } from "./hostSettingsView";
import {
	COMPUTER_QUIET_MS,
	formatQuietDay,
	HUB_COMPUTER_OFFLINE,
	quietSince,
	SERVER_QUIET_MS,
	withHubOfflineSince,
} from "./hubQuiet";
import { computerListItems, unreadHubs } from "./hubs";
import type { HubRow } from "./ipc";
import {
	DEFAULT_SETTINGS_PREFERENCES,
	saveSettingsPreferences,
} from "./settingsPreferences";

const ACCOUNT = {
	user: "dev",
	host_key_fingerprints: ["SHA256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
};

function hub(overrides: Partial<HubRow> = {}): HubRow {
	return {
		id: "SHA256:laptop",
		box_label: "Laptop",
		endpoint: "192.168.0.12:47821",
		relay_offered: true,
		...overrides,
	};
}

function setLanguage(language: "en" | "ko"): void {
	saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
}

afterEach(() => {
	localStorage.clear();
});

describe("hubQuiet (#2537)", () => {
	// Tuesday, December 22, 2026 15:00 local time.
	const NOW = new Date(2026, 11, 22, 15, 0, 0).getTime();

	it("applies a 1-day threshold for a server (with account) and a 3-day threshold for a computer", () => {
		const server = hub({ id: "SHA256:srv", box_label: "build-box", account: ACCOUNT });
		const computer = hub({ id: "SHA256:mac", box_label: "Laptop" });

		// Server: under 1 day says nothing; at 1 day counts as quiet.
		expect(
			quietSince({ ...server, offline_since_unix_ms: NOW - SERVER_QUIET_MS + 1 }, HUB_COMPUTER_OFFLINE, NOW),
		).toBeUndefined();
		expect(
			quietSince({ ...server, offline_since_unix_ms: NOW - SERVER_QUIET_MS }, HUB_COMPUTER_OFFLINE, NOW),
		).toBe(NOW - SERVER_QUIET_MS);

		// Computer: at 1 day or just under 3 days says nothing; at 3 days counts as quiet.
		expect(
			quietSince({ ...computer, offline_since_unix_ms: NOW - SERVER_QUIET_MS }, HUB_COMPUTER_OFFLINE, NOW),
		).toBeUndefined();
		expect(
			quietSince({ ...computer, offline_since_unix_ms: NOW - COMPUTER_QUIET_MS + 1 }, HUB_COMPUTER_OFFLINE, NOW),
		).toBeUndefined();
		expect(
			quietSince({ ...computer, offline_since_unix_ms: NOW - COMPUTER_QUIET_MS }, HUB_COMPUTER_OFFLINE, NOW),
		).toBe(NOW - COMPUTER_QUIET_MS);
	});

	it("requires the newest read to be hub_computer_offline and stays silent on first offline read after a week away", () => {
		const computer = hub({ offline_since_unix_ms: NOW - 5 * SERVER_QUIET_MS });
		expect(quietSince(computer, "hub_unreachable", NOW)).toBeUndefined();
		expect(quietSince(computer, "", NOW)).toBeUndefined();
		expect(quietSince(computer, undefined, NOW)).toBeUndefined();
		expect(quietSince(computer, HUB_COMPUTER_OFFLINE, NOW)).toBe(NOW - 5 * SERVER_QUIET_MS);

		// A phone unopened for a week finding the computer asleep once records `NOW` and says nothing yet.
		const firstSeen = withHubOfflineSince([hub()], "SHA256:laptop", HUB_COMPUTER_OFFLINE, NOW);
		expect(firstSeen?.[0].offline_since_unix_ms).toBe(NOW);
		expect(quietSince(firstSeen![0], HUB_COMPUTER_OFFLINE, NOW)).toBeUndefined();
	});

	it("tracks offline_since_unix_ms in memory: set once on offline, untouched by unreachable, cleared by any answer", () => {
		const initial = [hub()];

		// hub_unreachable changes nothing.
		expect(withHubOfflineSince(initial, "SHA256:laptop", "hub_unreachable", NOW)).toBeUndefined();

		// First hub_computer_offline sets the start time.
		const afterOffline = withHubOfflineSince(initial, "SHA256:laptop", HUB_COMPUTER_OFFLINE, NOW - 4 * SERVER_QUIET_MS);
		expect(afterOffline?.[0].offline_since_unix_ms).toBe(NOW - 4 * SERVER_QUIET_MS);

		// Repeat hub_computer_offline does not move the start time forward.
		expect(withHubOfflineSince(afterOffline!, "SHA256:laptop", HUB_COMPUTER_OFFLINE, NOW)).toBeUndefined();

		// hub_unreachable after offline leaves the stored time untouched.
		expect(withHubOfflineSince(afterOffline!, "SHA256:laptop", "hub_unreachable", NOW)).toBeUndefined();

		// Any answer clears it.
		const afterAnswer = withHubOfflineSince(afterOffline!, "SHA256:laptop", undefined, NOW);
		expect(afterAnswer?.[0].offline_since_unix_ms).toBeUndefined();
		expect(withHubOfflineSince(afterAnswer!, "SHA256:laptop", undefined, NOW)).toBeUndefined();

		// A list this phone is too old to read is an answer; an error without a code is not.
		const outdated = withHubOfflineSince(afterOffline!, "SHA256:laptop", "hub_phone_outdated", NOW);
		expect(outdated?.[0].offline_since_unix_ms).toBeUndefined();
		expect(withHubOfflineSince(afterOffline!, "SHA256:laptop", "", NOW)).toBeUndefined();
	});

	it("formats the day as a weekday within the last 6 days and a month-day date before that in en and ko", () => {
		// Tuesday Dec 22 -> Saturday Dec 19 (3 days ago) => weekday.
		const threeDaysAgo = new Date(2026, 11, 19, 10, 0, 0).getTime();
		expect(formatQuietDay(threeDaysAgo, NOW, "en")).toBe("Saturday");
		expect(formatQuietDay(threeDaysAgo, NOW, "ko")).toBe("토요일");

		// Tuesday Dec 22 -> Wednesday Dec 16 (6 days ago) => weekday.
		const sixDaysAgo = new Date(2026, 11, 16, 10, 0, 0).getTime();
		expect(formatQuietDay(sixDaysAgo, NOW, "en")).toBe("Wednesday");
		expect(formatQuietDay(sixDaysAgo, NOW, "ko")).toBe("수요일");

		// Tuesday Dec 22 -> Tuesday Dec 15 (7 days ago) => date, avoiding ambiguous weekday.
		const sevenDaysAgo = new Date(2026, 11, 15, 16, 0, 0).getTime();
		expect(formatQuietDay(sevenDaysAgo, NOW, "en")).toBe("December 15");
		expect(formatQuietDay(sevenDaysAgo, NOW, "ko")).toBe("12월 15일");

		// December 12 (10 days ago) => date.
		const dec12 = new Date(2026, 11, 12, 9, 0, 0).getTime();
		expect(formatQuietDay(dec12, NOW, "en")).toBe("December 12");
		expect(formatQuietDay(dec12, NOW, "ko")).toBe("12월 12일");
	});

	it("replaces the reach line in Settings › Computers for a quiet hub while keeping a single Forget button", () => {
		const quietServer = hub({
			id: "SHA256:srv",
			box_label: "build-box",
			account: ACCOUNT,
			offline_since_unix_ms: new Date(2026, 11, 20, 12, 0, 0).getTime(),
		});
		const workingLaptop = hub({ id: "SHA256:mac", box_label: "Laptop" });
		const errors = { "SHA256:srv": HUB_COMPUTER_OFFLINE, "SHA256:mac": "" };

		setLanguage("en");
		const enScreen = renderComputerListScreen(
			{ computers: computerListItems([quietServer, workingLaptop], errors, NOW) },
			{ back: () => {}, forget: () => {}, pair: () => {} },
		);
		const enRows = [...enScreen.querySelectorAll(".host-settings__item--computer")];
		expect(enRows).toHaveLength(2);
		const quietRow = enRows.find((row) => row.textContent?.includes("build-box"))!;
		const workingRow = enRows.find((row) => row.textContent?.includes("Laptop"))!;
		expect(quietRow.querySelector(".host-settings__endpoint--quiet")?.textContent).toBe(
			"No answer since Sunday. It may be off, or this phone was removed there.",
		);
		expect(quietRow.textContent).not.toContain("Reachable from anywhere");
		expect(quietRow.querySelectorAll("button")).toHaveLength(1);
		expect(workingRow.querySelector(".host-settings__endpoint")?.textContent).toBe("Reachable from anywhere");

		setLanguage("ko");
		const koScreen = renderComputerListScreen(
			{ computers: computerListItems([quietServer], errors, NOW) },
			{ back: () => {}, forget: () => {}, pair: () => {} },
		);
		expect(koScreen.querySelector(".host-settings__endpoint--quiet")?.textContent).toBe(
			"일요일부터 응답이 없습니다. 꺼져 있거나 거기서 이 폰이 등록 해제되었을 수 있습니다.",
		);
	});

	it("shows the quiet empty state on Home without a loader only when everything awaited has gone quiet", () => {
		const quietOld = hub({
			id: "SHA256:old",
			box_label: "Studio",
			offline_since_unix_ms: new Date(2026, 11, 12, 10, 0, 0).getTime(),
		});
		const quietServer = hub({
			id: "SHA256:srv",
			box_label: "build-box",
			account: ACCOUNT,
			offline_since_unix_ms: new Date(2026, 11, 20, 10, 0, 0).getTime(),
		});
		const freshOffline = hub({
			id: "SHA256:new",
			box_label: "Air",
			offline_since_unix_ms: NOW - 60_000,
		});
		const actions = {
			open: () => {},
			pair: () => {},
			settings: () => {},
			refresh: () => {},
			hold: () => {},
			openLink: () => {},
			dismissPhoneUpdate: () => {},
		};

		// 1 quiet computer in English: title, quiet line, forget hint, no loader.
		setLanguage("en");
		const oneUnread = unreadHubs([quietOld], {}, { "SHA256:old": HUB_COMPUTER_OFFLINE }, NOW);
		expect(oneUnread.quiet).toEqual({
			computers: ["Studio"],
			sinceMs: quietOld.offline_since_unix_ms,
		});
		const oneHome = renderHomeScreen(
			{
				census: [],
				hubs: [],
				layout: { placements: {}, desktop_order: [] },
				failures: [],
				busy: false,
				emptyMessage: "",
				unread: oneUnread,
			},
			actions,
			NOW,
		);
		expect(oneHome.querySelector(".dure-loader")).toBeNull();
		expect(oneHome.querySelector(".home__empty-title")?.textContent).toBe("No answer from Studio");
		expect(oneHome.querySelector(".home__empty-body")?.textContent).toContain(
			"No answer since December 12. It may be off, or this phone was removed there.",
		);
		expect(oneHome.querySelector(".home__empty-body")?.textContent).toContain(
			"You can forget it in Settings › Computers.",
		);

		// 2 quiet hubs in Korean: plural title and the longest-quiet one's day (December 12, not Sunday).
		setLanguage("ko");
		const manyUnread = unreadHubs(
			[quietOld, quietServer],
			{},
			{ "SHA256:old": HUB_COMPUTER_OFFLINE, "SHA256:srv": HUB_COMPUTER_OFFLINE },
			NOW,
		);
		expect(manyUnread.quiet?.sinceMs).toBe(quietOld.offline_since_unix_ms);
		const manyHome = renderHomeScreen(
			{
				census: [],
				hubs: [],
				layout: { placements: {}, desktop_order: [] },
				failures: [],
				busy: false,
				emptyMessage: "",
				unread: manyUnread,
			},
			actions,
			NOW,
		);
		expect(manyHome.querySelector(".dure-loader")).toBeNull();
		expect(manyHome.querySelector(".home__empty-title")?.textContent).toBe("컴퓨터 2대에서 응답이 없습니다");
		expect(manyHome.querySelector(".home__empty-body")?.textContent).toContain(
			"12월 12일부터 응답이 없습니다. 꺼져 있거나 거기서 이 폰이 등록 해제되었을 수 있습니다.",
		);
		expect(manyHome.querySelector(".home__empty-body")?.textContent).toContain(
			"설정 › 컴퓨터에서 잊을 수 있습니다.",
		);

		// Mixed: one quiet and one freshly offline -> still awaiting with a loader.
		const mixedUnread = unreadHubs(
			[quietOld, freshOffline],
			{},
			{ "SHA256:old": HUB_COMPUTER_OFFLINE, "SHA256:new": HUB_COMPUTER_OFFLINE },
			NOW,
		);
		expect(mixedUnread.quiet).toBeUndefined();
		const mixedHome = renderHomeScreen(
			{
				census: [],
				hubs: [],
				layout: { placements: {}, desktop_order: [] },
				failures: [],
				busy: false,
				emptyMessage: "",
				unread: mixedUnread,
			},
			actions,
			NOW,
		);
		expect(mixedHome.querySelector(".dure-loader")).not.toBeNull();

		// While another computer is reachable, Home says nothing about the quiet hub.
		const withWorkingHome = renderHomeScreen(
			{
				census: [],
				hubs: [{ hubId: "SHA256:ok", hubLabel: "Work", reachable: true, sessions: [] }],
				layout: { placements: {}, desktop_order: [] },
				failures: [],
				busy: false,
				emptyMessage: "",
				unread: oneUnread,
			},
			actions,
			NOW,
		);
		expect(withWorkingHome.querySelector(".home__empty-title")?.textContent).not.toContain("Studio에서 응답이 없습니다");
		expect(withWorkingHome.querySelector(".dure-loader")).not.toBeNull();
	});
});
