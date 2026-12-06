import { beforeEach, describe, expect, it } from "vitest";
import { continuationTimeLabel } from "@/lib/agents/chat/turnFailureReason";
import { recoveryText } from "./agentRowText";
import { currentLanguage, t } from "./i18n";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";

describe("mobile message resolution", () => {
	beforeEach(() => localStorage.clear());

	it.each([
		[
			"en",
			"Installation on AWS is unknown. It will be checked when you start.",
			"Start agent",
			"Biometric authentication for approvals",
		],
		[
			"ko",
			"AWS의 설치 여부는 아직 모릅니다. 시작할 때 확인합니다.",
			"에이전트 시작",
			"승인 시 생체 인증",
		],
	] as const)(
		"resolves semantic IDs and legacy messages in %s",
		(language, note, legacy, biometricLabel) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		expect(t("launch.provider.checkOnStart", { host: "AWS" })).toBe(note);
		expect(t("에이전트 시작")).toBe(legacy);
		expect(t("settings.security.approvalBiometric")).toBe(biometricLabel);
		for (const id of [
			"launch.worktree.unsupported",
			"launch.worktree.originalFolder",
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
		expect(text).toContain(continuationTimeLabel(atMs, language, atMs - 60_000));
	});

	/** #1329: a held agent's row names the account it waits for and why, as
	 * the desktop's does: the time first and the reason last, so a narrow
	 * row cuts the reason, never the time. */
	it.each([
		[
			"en",
			"Waiting for Work until {time} (no other account in its organization)",
			"Waiting for Default account until {time} (kept on this account)",
		],
		[
			"ko",
			"{time}까지 Work에서 대기 (같은 조직 계정 없음)",
			"{time}까지 기본 계정에서 대기 (이 계정에 고정됨)",
		],
	] as const)("says why a waiting agent stays on its account in %s", (language, organization, pinned) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		const atMs = new Date(2026, 10, 27, 8, 40).getTime();
		const time = continuationTimeLabel(atMs, language, atMs - 60_000);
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
