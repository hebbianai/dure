import { beforeEach, describe, expect, it } from "vitest";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { recoveryText } from "./agentRowText";
import { currentLanguage, t } from "./i18n";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";

describe("mobile message resolution", () => {
	beforeEach(() => localStorage.clear());

	it.each([
		[
			"en",
			"Update the backend to start a new agent from this note.",
			"New agent",
			"Biometric authentication for approvals",
		],
		[
			"ko",
			"이 내용으로 새 에이전트를 시작하려면 컴퓨터의 Dure를 업데이트하세요.",
			"새 에이전트",
			"승인 시 생체 인증",
		],
	] as const)(
		"resolves semantic IDs and legacy messages in %s",
		(language, note, legacy, biometricLabel) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		expect(t("new.updateBackend")).toBe(note);
		expect(t("새 에이전트")).toBe(legacy);
		expect(t("settings.security.approvalBiometric")).toBe(biometricLabel);
		for (const id of [
			"new.runBlocked",
			"new.offline",
			"settings.security.approvalBiometric",
			"settings.security.enableApprovalBiometricReason",
			"settings.security.disableApprovalBiometricReason",
			"settings.security.biometricFailed",
			"approval.biometricRequired",
			"approval.biometricCancelled",
			"approval.biometricUnavailable",
			"approval.biometricFailedToSend",
			"home.needsYou.error",
			"home.needsYou.unexpectedExit",
			"home.needsYou.signInExit",
			"home.needsYou.signInExitServer",
			"home.row.manages",
			"home.row.managedNeedYou",
			"home.row.managedWorking",
			"home.row.continuesAt",
			"chat.copyCode",
		]) {
			expect(t(id)).not.toBe(id);
		}
		},
	);

	/** The time is formatted in the language of the words around it. */
	it.each([
		["en", "Continues at"],
		["ko", "이어서 진행"],
	] as const)("says when an agent continues in %s", (language, words) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		expect(currentLanguage()).toBe(language);
		const atMs = new Date(2026, 10, 27, 15, 10).getTime();
		const text = recoveryText({ continuesAtMs: atMs }, atMs - 60_000);
		expect(text).toContain(words);
		expect(text).toContain(clockTimeLabel(atMs, language, atMs - 60_000));
	});

	/** #1329: a held agent's row names the account it waits for and, for
	 * another organization, why: the time first, so a narrow row cuts the
	 * account or the reason, never the time. A pin is the row's lock. */
	it.each([
		[
			"en",
			"Waiting until {time} on Work (no other account in its organization)",
			"Waiting until {time} on Default account",
		],
		[
			"ko",
			"{time}까지 Work 계정에서 대기 (같은 조직 계정 없음)",
			"{time}까지 기본 계정에서 대기",
		],
	] as const)("says why a waiting agent stays on its account in %s", (language, organization, pinned) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		const atMs = new Date(2026, 10, 27, 8, 40).getTime();
		const time = clockTimeLabel(atMs, language, atMs - 60_000);
		expect(
			recoveryText(
				{ continuesAtMs: atMs, heldReason: "other_organization", heldAccount: "Work" },
				atMs - 60_000,
			),
		).toBe(organization.replace("{time}", time));
		// The provider's own login has no name of its own.
		expect(recoveryText({ continuesAtMs: atMs, heldReason: "pinned" }, atMs - 60_000)).toBe(
			pinned.replace("{time}", time),
		);
	});

	/** A finished turn is all Dure knows, so a result never reads as "done". */
	it.each([
		["en", "Has a result"],
		["ko", "결과 있음"],
	] as const)("names a finished turn as a result in %s", (language, result) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		expect(t("home.finished.title")).toBe(result);
	});
});
