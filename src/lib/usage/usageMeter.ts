// 사용량 배지(DesktopBar)의 순수 파생 로직 (hebbian-frontend-ow9).
//
// 배경: Claude 로그에는 provider가 계산한 rate-limit %가 없다(서버측, /usage로만
// 노출). 그래서 ccusage 같은 로컬 트래커는 %가 아니라 토큰/코스트를 보여준다.
// Codex 로그에는 실제 rate_limits(primary/secondary.{used_percent,window_minutes,
// resets_at})가 있으니 그 %를 그대로 쓴다. 이 모듈은 그 차이를 정직하게 반영한다.

interface CodexRateLimitUsage {
  /** Provider가 보고한 안정적인 bucket id. 일반 Codex는 "codex". */
  limitId: string;
  /** 사용자에게 보여줄 모델/한도 이름. 일반 한도는 null일 수 있다. */
  limitName: string | null;
  usedPercent: number | null;
  usedPercentWeekly: number | null;
  resetsAt: number | null;
  weeklyResetsAt: number | null;
}

export interface ProviderUsage {
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
  total: number;
  /** 단기(5h) 한도 사용률(%) — Codex는 세션 로그 실측, Claude는 statusLine
   *  수집기 캐시 실측(수집기 미설치면 null). */
  usedPercent: number | null;
  /** 주간(7일) 한도 사용률(%). */
  usedPercentWeekly: number | null;
  /** 단기 한도 리셋 시각(epoch seconds). */
  resetsAt: number | null;
  /** 주간 한도 리셋 시각(epoch seconds). */
  weeklyResetsAt: number | null;
  /** Codex가 별도 예산으로 보고한 limit_id별 최신 한도. */
  rateLimits: readonly CodexRateLimitUsage[];
}

/** Compact decimal units; promote rounded boundaries instead of showing 1000M. */
export function fmtTokens(n: number): string {
  if (n < 1_000 || !Number.isFinite(n)) return String(n);
  const units = ["k", "M", "B", "T"];
  for (let i = 0; i < units.length; i++) {
    const digits = Math.min(i, 2);
    const value = Number((n / 1000 ** (i + 1)).toFixed(digits));
    if (value < 1000 || i === units.length - 1) return `${value}${units[i]}`;
  }
  return String(n);
}

/** epoch(초) 리셋 시각 → "23m" / "3h 40m" / "2d 5h". 과거·부재면 null.
 *  단위 하나로 뭉개면(예: 3h 40m → "4h") 리셋 임박 판단이 어긋난다는
 *  사용자 피드백으로 두 단위 조합 표시 (2026-07-29). */
export function fmtReset(resetsAtSec: number | null | undefined, nowSec: number): string | null {
  if (!resetsAtSec) return null;
  const dsec = resetsAtSec - nowSec;
  if (dsec <= 0) return null;
  if (dsec < 3600) return `${Math.max(1, Math.round(dsec / 60))}m`;
  if (dsec < 86400) {
    const hours = Math.floor(dsec / 3600);
    const minutes = Math.round((dsec % 3600) / 60);
    if (minutes === 60) return `${hours + 1}h`;
    return minutes === 0 ? `${hours}h` : `${hours}h ${minutes}m`;
  }
  const days = Math.floor(dsec / 86400);
  const hours = Math.round((dsec % 86400) / 3600);
  if (hours === 24) return `${days + 1}d`;
  return hours === 0 ? `${days}d` : `${days}d ${hours}h`;
}

/** Claude 헤드라인 토큰: 입력+출력만. 캐시 생성은 컨텍스트 관리 부산물이라
 *  전체의 80%+를 차지하며 체감 사용량과 동떨어진 거대 수치를 만든다
 *  (2026-07-29 실측: 5h 3.3M 중 84%가 cacheWrite — 사용자 "너무 많아 보임").
 *  캐시 생성·읽기는 팝오버 분해 행에 따로 보여준다. 실제 한도 %는 statusLine
 *  수집기 실측이 담당한다(가짜 % 금지 원칙 유지). */
export function claudeUsedTokens(u: ProviderUsage): number {
  return u.input + u.output;
}

type CompactUsageLevel = "unknown" | "normal" | "warning" | "danger";

/** 이 사용률부터 위험 구간이다. */
const DANGER_USAGE_PCT = 85;

export interface CompactUsageIndicator {
  /** Ring에 그릴 0..100 사용률. null은 provider 실측이 없다는 뜻이다. */
  pct: number | null;
  level: CompactUsageLevel;
  /** 상단 공간을 쓰는 숫자는 주의 구간부터만 노출한다. */
  showLabel: boolean;
}

/** DesktopBar의 compact usage ring 파생값. 상단은 위험도만 빠르게 알리고,
 *  정상 구간의 정확한 수치와 reset/token 정보는 tooltip/popover에 남긴다.
 *  `partialLimitReached` flags that another independent quota pool is
 *  exhausted while at least one pool still has room, so the warning tone and
 *  percentage stay visible even below 60%. */
export function compactUsageIndicator(
  pct: number | null,
  options?: { partialLimitReached?: boolean },
): CompactUsageIndicator {
  if (pct == null || !Number.isFinite(pct)) {
    return { pct: null, level: "unknown", showLabel: false };
  }
  const clamped = Math.min(100, Math.max(0, pct));
  if (clamped >= DANGER_USAGE_PCT) return { pct: clamped, level: "danger", showLabel: true };
  if (clamped >= 60 || options?.partialLimitReached) {
    return { pct: clamped, level: "warning", showLabel: true };
  }
  return { pct: clamped, level: "normal", showLabel: false };
}

export interface CodexMeter {
  /** 표시할 사용률(%) — 5h가 있으면 5h, 없으면 weekly, 둘 다 없으면 null.
   *  단 weekly가 위험 구간이면서 5h보다 높으면 weekly. */
  pct: number | null;
  /** 어느 창의 값인지 — null이면 데이터 없음. */
  window: "5h" | "weekly" | null;
  /** 리셋까지 남은 시간 라벨(있으면). */
  resetLabel: string | null;
}

function rateLimitMeter(
  usedPercent: number | null,
  usedPercentWeekly: number | null,
  resetsAt: number | null,
  weeklyResetsAt: number | null,
  nowSec: number,
): CodexMeter {
  // 평소에는 5h 창을 보이지만, 위험 구간의 weekly 창은 5h가 얼마나 남았든
  // 계정을 막으므로 그쪽이 더 높으면 weekly를 보인다. 이미 리셋된 weekly는 제외.
  const weeklyBinds =
    usedPercentWeekly != null &&
    usedPercentWeekly >= DANGER_USAGE_PCT &&
    (usedPercent == null || usedPercentWeekly > usedPercent) &&
    (weeklyResetsAt == null || weeklyResetsAt > nowSec);
  if (usedPercent != null && !weeklyBinds) {
    return { pct: usedPercent, window: "5h", resetLabel: fmtReset(resetsAt, nowSec) };
  }
  if (usedPercentWeekly != null) {
    return {
      pct: usedPercentWeekly,
      window: "weekly",
      resetLabel: fmtReset(weeklyResetsAt, nowSec),
    };
  }
  return { pct: null, window: null, resetLabel: null };
}

/** provider가 보고한 실제 rate-limit %를 고른다. 5h 창을 우선하되, weekly만
 *  있으면 weekly를 쓴다. 데이터가 없으면 null — 절대 0%/100%로 위장하지 않는다. */
export function codexMeter(u: ProviderUsage, nowSec: number): CodexMeter {
  return rateLimitMeter(
    u.usedPercent,
    u.usedPercentWeekly,
    u.resetsAt,
    u.weeklyResetsAt,
    nowSec,
  );
}

/** A limit the provider reports beside its general one, such as one model's
 *  own budget, by the provider's id and name. `window` is null when the
 *  provider does not say which period the limit covers. */
export interface NamedLimitMeter extends CodexMeter {
  limitId: string;
  limitName: string | null;
  weeklyPct: number | null;
  weeklyResetLabel: string | null;
}

/** Which window of a separate limit an account row shows: its weekly window
 *  when the provider reports one, else the window that binds. The words
 *  around it are each screen's own; this is the one choice of numbers. */
export interface SeparateLimitReading {
  limitId: string;
  limitName: string | null;
  window: "5h" | "weekly" | null;
  pct: number;
  resetLabel: string | null;
}

export function separateLimitReading(meter: NamedLimitMeter): SeparateLimitReading {
  const weekly = meter.weeklyPct != null;
  return {
    limitId: meter.limitId,
    limitName: meter.limitName,
    window: weekly ? "weekly" : meter.window,
    pct: meter.weeklyPct ?? meter.pct ?? 0,
    resetLabel: weekly ? meter.weeklyResetLabel : meter.resetLabel,
  };
}

/** 일반 codex 예산과 독립적인 모델별 bucket만 반환한다. 이름을 하드코딩하지
 *  않아 새 모델 limit_id가 추가돼도 백엔드가 보고한 이름으로 바로 표시된다. */
export function codexModelMeters(u: ProviderUsage, nowSec: number): NamedLimitMeter[] {
  return (u.rateLimits ?? [])
    .filter((limit) => limit.limitId !== "codex")
    .map((limit) => ({
      limitId: limit.limitId,
      limitName: limit.limitName,
      weeklyPct: limit.usedPercentWeekly,
      weeklyResetLabel: fmtReset(limit.weeklyResetsAt, nowSec),
      ...rateLimitMeter(
        limit.usedPercent,
        limit.usedPercentWeekly,
        limit.resetsAt,
        limit.weeklyResetsAt,
        nowSec,
      ),
    }))
    .filter((limit) => limit.pct != null);
}

/** A limit used up to its budget: the provider stops the account, or bills
 *  credits instead. */
export function limitReached(pct: number | null | undefined): boolean {
  return pct != null && pct >= 100;
}

/** The fullest of several meters, for a headline that must not hide a limit
 *  that is closer to running out; null when none has a reading. */
export function highestPct(meters: readonly CodexMeter[]): number | null {
  return meters.reduce<number | null>(
    (highest, meter) =>
      meter.pct == null ? highest : Math.max(highest ?? meter.pct, meter.pct),
    null,
  );
}

function finiteMax(
  a: number | null | undefined,
  b: number | null | undefined,
): number | null {
  const aOk = a != null && Number.isFinite(a);
  const bOk = b != null && Number.isFinite(b);
  if (aOk && bOk) return Math.max(a, b);
  return aOk ? a : bOk ? b : null;
}

/** Ring summary for a provider whose quotas are independent per-model pools
 *  with no shared overall budget (such as Antigravity). Each pool's usage is
 *  the peak across its windows. When some pools are exhausted while at least
 *  one pool still has room, report the highest available pool's peak with
 *  `partialLimitReached: true` instead of a solid 100% danger ring. */
export function independentPoolUsage(meters: readonly NamedLimitMeter[]): {
  pct: number | null;
  partialLimitReached: boolean;
} {
  const poolPeaks = new Map<string, number>();
  for (const meter of meters) {
    const peak = finiteMax(meter.pct, meter.weeklyPct);
    if (peak == null) continue;
    const pool = meter.limitName ?? meter.limitId;
    const prev = poolPeaks.get(pool);
    poolPeaks.set(pool, prev == null ? peak : Math.max(prev, peak));
  }
  const peaks = [...poolPeaks.values()];
  if (peaks.length === 0) {
    return { pct: null, partialLimitReached: false };
  }
  const available = peaks.filter((peak) => !limitReached(peak));
  const someExhausted = available.length < peaks.length;
  if (someExhausted && available.length > 0) {
    return { pct: Math.max(...available), partialLimitReached: true };
  }
  return { pct: Math.max(...peaks), partialLimitReached: false };
}

/** Claude: statusLine 수집기 캐시의 실측 %가 있으면 Codex와 같은 의미의 미터.
 *  없으면 pct=null — 호출자가 토큰 표시로 폴백한다(가짜 % 금지). */
export function claudeMeter(u: ProviderUsage, nowSec: number): CodexMeter {
  return codexMeter(u, nowSec);
}

/** 경과 시간 라벨 — "1m" / "34m" / "2h" / "3d" (fmtReset과 같은 어휘).
 *  부재·미래면 null. 문장("N 전 수집")은 호출자가 i18n으로 감싼다. */
export function fmtAgo(pastSec: number | null | undefined, nowSec: number): string | null {
  if (!pastSec) return null;
  const dsec = nowSec - pastSec;
  if (dsec < 0) return null;
  if (dsec < 3600) return `${Math.max(1, Math.round(dsec / 60))}m`;
  if (dsec < 86400) return `${Math.round(dsec / 3600)}h`;
  return `${Math.round(dsec / 86400)}d`;
}
