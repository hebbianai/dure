/**
 * Which usage the report attributes to one account (hebbian-frontend-55o4).
 *
 * The providers differ in what can be attributed to an account, and the
 * types show it: forcing them into one shape would invent numbers.
 *
 * - Codex: the conversation→credential journal (wa6s) attributes each
 *   session, so tokens and limit percentages are per account. A session the
 *   journal has no evidence for stays unattributed and never folds into the
 *   active account's.
 * - Claude: the account overlays share one transcript store
 *   (~/.claude/projects) through symlinks, so tokens cannot be attributed at
 *   all. Each account's limits come on the usage report as the backend
 *   reads them (`claudeLogins`), not from here.
 */
import type { ProviderUsage } from "@/lib/usage/usageMeter";

export interface CodexAccountUsage {
	/** attributed=true이면서 null이면 기본 credential. */
	credentialId: string | null;
	/** 저널 근거가 있는지. false면 '미분류' 묶음이다. */
	attributed: boolean;
	/** 근거가 전부 '관측'뿐인지 — 이미 돌던 runtime generation에 재부착한
	 *  launch라 그 credential이 대화를 만들었다는 증명은 아니다. 장수 세션은
	 *  generation을 다시 만들지 않으므로 이 등급이 없으면 그 계정은 영영
	 *  비어 보인다. 숫자는 쓰되 UI가 근거 등급을 밝힌다. */
	observedOnly: boolean;
	usage: ProviderUsage;
}

/** 이 계정으로 귀속된 Codex 사용량. 귀속 근거가 없으면 undefined. */
export function codexAccountUsage(
	accounts: CodexAccountUsage[] | undefined,
	credentialId: string | undefined | null,
): CodexAccountUsage | undefined {
	const id = credentialId ?? null;
	return accounts?.find(
		(entry) => entry.attributed && entry.credentialId === id,
	);
}

/** 어느 계정에도 귀속되지 않은 Codex 사용량(저널 이전·앱 밖 세션). */
export function codexUnattributedUsage(
	accounts: CodexAccountUsage[] | undefined,
): CodexAccountUsage | undefined {
	return accounts?.find((entry) => !entry.attributed);
}

/** 표시할 사용량과 그것이 계정 범위인지. scoped=false면 전체 합계이며,
 *  UI는 그 사실을 밝혀야 한다 — 합계를 계정 값인 척 보여주면 계정을 바꿔도
 *  숫자가 안 변하는 그 버그로 되돌아간다. */
export interface ScopedUsage {
	usage: ProviderUsage;
	scoped: boolean;
	/** 이 계정 숫자의 근거가 재부착 관측뿐인지 — UI가 그 등급을 밝혀야 한다. */
	observedOnly?: boolean;
}

/** A provider's usage with no limit read. */
export const NO_RATE_LIMIT = {
	usedPercent: null,
	usedPercentWeekly: null,
	resetsAt: null,
	weeklyResetsAt: null,
	usedPercentCapturedAt: null,
	rateLimits: [],
} as const;

/** Codex 헤드라인: 저널로 이 계정에 귀속된 세션만. 귀속 근거가 하나도 없으면
 *  (저널 도입 전 세션뿐) 전체 합계로 폴백하되 scoped=false로 알린다. */
export function codexUsageForAccount(
	total: ProviderUsage,
	accounts: CodexAccountUsage[] | undefined,
	credentialId: string | undefined | null,
): ScopedUsage {
	if (!accounts?.some((entry) => entry.attributed))
		return { usage: total, scoped: false };
	const entry = codexAccountUsage(accounts, credentialId);
	return entry
		? { usage: entry.usage, scoped: true, observedOnly: entry.observedOnly }
		: {
				usage: {
					...total,
					...NO_RATE_LIMIT,
					input: 0,
					output: 0,
					cacheRead: 0,
					cacheWrite: 0,
					total: 0,
				},
				scoped: true,
			};
}
