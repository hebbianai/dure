// preflight 결과를 화면 낱말로 옮긴다 — 설정 › 프로바이더의 순수 로직.
//
// 이 모듈이 생긴 이유: 예전에는 `ready` 불리언 하나만 보고 false면 전부
// "설치 안 됨"이라고 썼다. 백엔드는 이미 원인을 status로 구분해 주는데
// (`environment_timeout`은 "로그인 셸 환경을 못 읽었다"이지 "CLI가 없다"가
// 아니다) 화면이 그걸 버리고 단언한 것이다. 실제로 2026-08-11에 멀쩡히 설치된
// claude가 "Not installed"로 떴다 — 사용자를 재설치하러 보내는 거짓말이다.
//
// 원칙: 모르는 것을 아는 것처럼 쓰지 않는다. 확인 실패와 부재는 다른 낱말이다.
//
// The detail sentence comes from the same status, in the app's language
// (#2022). The preflight's own `message`, the native side's English, sits
// beneath it with credentials redacted: it names what a person fixes (the
// shell's failing line, the CLI's own error, where a command was found).

import { t } from "@/lib/i18n";
import type { ProviderPreflight, ProviderPreflightStatus } from "@/lib/ipc";
import { redactCredentials } from "@/lib/platform/credentialRedaction";

type PreflightTone = "ok" | "warn";

type NotReadyKey = "unknown" | "missing" | "unusable";

type PreflightKey = "checking" | "installed" | NotReadyKey;

export interface PreflightDisplay {
	/** What the probe said, for decisions such as offering Install. */
	key: PreflightKey;
	/** The state word for `key`, in the app's language. */
	label: string;
	tone: PreflightTone;
	/** Why the CLI is not ready, in the app's language. Absent while checking
	 *  and once ready: the row shows the executable's path then. */
	detail?: string;
	/** The preflight's own words beneath `detail`, credentials redacted. */
	message?: string;
}

/** 상태 낱말. `ready` 불리언만 보던 시절에는 로그인 셸 환경 조회가 시간 안에
 *  안 끝난 것까지 "설치 안 됨"으로 단언해, 멀쩡히 깔린 CLI를 두고 재설치하러
 *  가게 만들었다 (2026-08-11 실측). */
const LABEL: Record<PreflightKey, () => string> = {
	checking: () => t("common.checking"),
	installed: () => t("common.installed"),
	unknown: () => t("common.unverified"),
	missing: () => t("common.notInstalled"),
	unusable: () => t("settings.providers.cli.unusable"),
};

interface NotReady {
	key: NotReadyKey;
	detail: (preflight: ProviderPreflight) => string;
}

/** The path a found-but-unusable command was found at; the command name when
 *  the backend did not report one. */
const foundAt = (preflight: ProviderPreflight) => preflight.commandPath ?? preflight.command;

type NotReadyStatus = Exclude<ProviderPreflightStatus, "ready">;

/** Every status that is not `ready`, with its word and its sentence. */
const NOT_READY: Record<NotReadyStatus, NotReady> = {
	// 확인 자체가 실패한 상태들 — CLI의 존재 여부에 대해 아무것도 말해 주지 않는다.
	environment_timeout: {
		key: "unknown",
		detail: ({ command }) => t("settings.providers.cli.environmentTimeout", { command }),
	},
	environment_failed: {
		key: "unknown",
		detail: ({ command }) => t("settings.providers.cli.environmentFailed", { command }),
	},
	// 찾지 못한 상태들 — 여기서만 "설치 안 됨"이라고 말할 자격이 있다.
	not_found: {
		key: "missing",
		detail: ({ command }) => t("settings.providers.cli.notFound", { command }),
	},
	path_missing: {
		key: "missing",
		detail: ({ command }) => t("settings.providers.cli.outsidePath", { command }),
	},
	// 찾았지만 쓸 수 없는 상태들. "없다"와 구분해야 사용자가 할 일이 달라진다
	// (재설치가 아니라 심링크·권한을 고쳐야 한다).
	broken_symlink: {
		key: "unusable",
		detail: (preflight) => t("settings.providers.cli.brokenLink", { path: foundAt(preflight) }),
	},
	not_executable: {
		key: "unusable",
		detail: (preflight) =>
			t("settings.providers.cli.notExecutable", { path: foundAt(preflight) }),
	},
	// The path resolved, so the CLI is there; whether it runs is not known.
	version_timeout: {
		key: "unknown",
		detail: ({ command, versionTimeoutMs }) =>
			t("settings.providers.cli.versionTimeout", {
				command,
				seconds: Math.round(versionTimeoutMs / 1000),
			}),
	},
	version_failed: {
		key: "unknown",
		detail: ({ command }) => t("settings.providers.cli.versionFailed", { command }),
	},
};

/** What Settings shows for a key: its word, its tone and any sentences. */
function shown(key: PreflightKey, sentences: Pick<PreflightDisplay, "detail" | "message"> = {}): PreflightDisplay {
	const tone = key === "checking" || key === "installed" ? "ok" : "warn";
	return { key, label: LABEL[key](), tone, ...sentences };
}

export function preflightDisplay(
	preflight: ProviderPreflight | null | undefined,
): PreflightDisplay {
	if (preflight === undefined) return shown("checking");
	// IPC 자체가 실패한 경우도 "모름"이다 — 물어보지 못한 것과 물어봤는데
	// 환경을 못 읽은 것은 사용자 입장에서 같은 상태다.
	if (preflight === null) return shown("unknown", { detail: t("settings.providers.statusCheckFailed") });
	if (preflight.ready) return shown("installed");
	// A status this build does not know is not absence either: it never falls
	// to "not installed".
	const notReady = NOT_READY[preflight.status as NotReadyStatus] as NotReady | undefined;
	const message = redactCredentials(preflight.message).trim();
	return shown(notReady?.key ?? "unknown", {
		detail: notReady?.detail(preflight) ?? t("settings.providers.statusCheckFailed"),
		...(message ? { message } : {}),
	});
}
