import { beforeEach, describe, expect, it } from "vitest";
import { clockTimeLabel } from "@/lib/ui/clockTime";
import { recoveryText } from "./agentRowText";
import { currentLanguage, t } from "./i18n";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";

describe("mobile message resolution", () => {
	beforeEach(() => localStorage.clear());

	it("uses one Korean form with or without the agent’s name", () => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko" });
		expect(t("common.compacting")).toBe("대화 압축 중");
		expect(t("common.compactingConversation")).toBe("대화 압축 중");
		expect(t("talk.delivery.compacting", { agent: "릴리스 점검" })).toBe("압축이 끝나면 릴리스 점검에게 전달됩니다.");
		expect(t("chat.sentWhileCompacting")).toBe("압축이 끝나면 에이전트에게 전달됩니다.");
	});

	it.each([
		["en", "verify", "Restart Dure on the computer"],
		["ko", "verify", "컴퓨터에서 Dure를 다시 시작"],
		["en", "unreachable", "local network"],
		["ko", "unreachable", "로컬 네트워크"],
	] as const)("gives the recovery advice in %s for %s", (language, code, advice) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		expect(t(`terminal.attach.${code}`)).toContain(advice);
	});

	it.each([
		[
			"en",
			"Update the backend to start a new agent from this note.",
			"Connect a computer",
			"Biometrics for approvals",
		],
		[
			"ko",
			"이 내용으로 새 에이전트를 시작하려면 컴퓨터의 Dure를 업데이트하세요.",
			"컴퓨터 연결",
			"승인 시 생체 인증",
		],
	] as const)(
		"resolves semantic IDs and legacy messages in %s",
		(language, note, legacy, biometricLabel) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		expect(t("new.updateBackend")).toBe(note);
		expect(t("컴퓨터 연결")).toBe(legacy);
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
			"agents.chat.lifecycle.turn_failed",
			"home.needsYou.unexpectedExit",
			"home.needsYou.signInExit",
			"home.needsYou.signInExitServer",
			"new.folderWaitingServer",
			"home.row.continuesAt",
			"home.row.limitReached",
			"chat.returned.rateLimited",
			"chat.returned.rateLimitedFor",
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
			"Waiting until {time} on Work (kept on this account by recovery groups)",
			"Waiting until {time} on Default account",
		],
		[
			"ko",
			"{time}까지 Work 계정에서 대기 (같은 조직 계정 없음)",
			"{time}까지 Work 계정에서 대기 (복구 그룹 설정으로 이 계정에 유지)",
			"{time}까지 기본 계정에서 대기",
		],
	] as const)("says why a waiting agent stays on its account in %s", (language, organization, outsideGroup, pinned) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		const atMs = new Date(2026, 10, 27, 8, 40).getTime();
		const time = clockTimeLabel(atMs, language, atMs - 60_000);
		expect(
			recoveryText(
				{ continuesAtMs: atMs, heldReason: "other_organization", heldAccount: "Work" },
				atMs - 60_000,
			),
		).toBe(organization.replace("{time}", time));
		expect(
			recoveryText(
				{ continuesAtMs: atMs, heldReason: "outside_group", heldAccount: "Work" },
				atMs - 60_000,
			),
		).toBe(outsideGroup.replace("{time}", time));
		// The provider's own login has no name of its own.
		expect(recoveryText({ continuesAtMs: atMs, heldReason: "pinned" }, atMs - 60_000)).toBe(
			pinned.replace("{time}", time),
		);
	});

	/** #3928: how long an agent has rested, in its largest unit. */
	it.each([
		["en", "Resting · 2 days", "Resting"],
		["ko", "쉬는 중 · 2일", "쉬는 중"],
	] as const)("says that an agent rests in %s", (language, days, first) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		expect(recoveryText({ restingSinceMs: 0 }, 50 * 3_600_000)).toBe(days);
		expect(recoveryText({ restingSinceMs: 0 }, 59_000)).toBe(first);
	});

	/** #2170: a reached model-group limit says so with its reset time in en
	 * and ko, only while the reset time is in the future. */
	it.each([
		["en", "Limit reached · resets at {time}"],
		["ko", "한도 도달 · {time}에 초기화"],
	] as const)("says when an agent's limit resets in %s only while in the future", (language, expected) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		const atMs = new Date(2026, 10, 27, 15, 10).getTime();
		const time = clockTimeLabel(atMs, language, atMs - 60_000);
		expect(recoveryText({ limitResetsAtMs: atMs }, atMs - 60_000)).toBe(
			expected.replace("{time}", time),
		);
		expect(recoveryText({ limitResetsAtMs: atMs }, atMs)).toBeUndefined();
		expect(recoveryText({ limitResetsAtMs: atMs }, atMs + 60_000)).toBeUndefined();
	});
});
