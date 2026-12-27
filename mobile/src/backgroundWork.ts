import {
  type BackgroundWorkStatus,
  type BackgroundWorkTimes,
  backgroundWorkHiddenCount,
  backgroundWorkShown,
  backgroundWorkStanding,
  backgroundWorkTally,
  formatBackgroundWorkElapsed,
} from "@/lib/agents/backgroundWorkRows";
import { currentLanguage, t } from "./i18n";
import { relativeTime } from "./relativeTime";

/**
 * The computer's answer to `AgentBackgroundWorkV1`: the agent's subagents,
 * workflows, shells and monitors, decided on the computer from the
 * provider's records behind the Host's facts. The phone only renders it,
 * by the rule the desktop's Work detail shows it with
 * (`@/lib/agents/backgroundWorkRows`).
 */
export interface BackgroundWorkItem {
  id: string;
  /** `subagent`, `workflow`, `shell`, `monitor`, or a kind a newer computer sends. */
  kind: string;
  /** The model-written description; never a command. */
  label?: string;
  started_unix_ms: number;
  /** When a running item last wrote to its own records. */
  last_activity_unix_ms?: number;
  /** How and when an ended item ended; `outcome` may be one a newer computer names. */
  end?: { outcome: string; ended_unix_ms: number };
}

export interface BackgroundWorkAnswer {
  hub_conversation_version: number;
  outcome: "listed" | "refused";
  /** What runs. */
  items?: BackgroundWorkItem[];
  /** What ended since the earliest of it started; absent from an older computer. */
  ended?: BackgroundWorkItem[];
  counts?: {
    subagents: number;
    workflows: number;
    shells: number;
    monitors: number;
  };
  truncated?: boolean;
  /** The computer's clock as it answered, the clock every time here is on
   * (`computerClock`); absent from an older computer. */
  now_unix_ms?: number;
  code?: string;
  detail?: string;
}

/** One piece of the work as a row says it. */
interface BackgroundWorkRow {
  key: string;
  status: BackgroundWorkStatus;
  label: string;
  kind: string;
  /** Where it stands, with when it ended or last did something, or how long it has run. */
  when: string;
}

/** The folded line, its rows, and how many running items the answer did not carry. */
export interface BackgroundWorkView {
  summary: string;
  rows: BackgroundWorkRow[];
  hidden: number;
}

const KIND_COPY: Record<string, string> = {
  subagent: "chat.backgroundWork.kind.subagent",
  workflow: "chat.backgroundWork.kind.workflow",
  shell: "chat.backgroundWork.kind.shell",
  monitor: "chat.backgroundWork.kind.monitor",
};

/** The words for a row's time, by where it stands. */
const WHEN_COPY: Readonly<Record<BackgroundWorkStatus, string>> = {
  running: "chat.backgroundWork.activeAgo",
  completed: "chat.backgroundWork.doneAgo",
  failed: "chat.backgroundWork.failedAgo",
  stopped: "chat.backgroundWork.stoppedAgo",
};

/** The words the folded line counts each state with. */
const SUMMARY_COPY: Readonly<Record<BackgroundWorkStatus, string>> = {
  running: "chat.backgroundWork.running",
  failed: "chat.backgroundWork.failed",
  stopped: "chat.backgroundWork.stopped",
  completed: "chat.backgroundWork.done",
};

type EndOutcome = NonNullable<BackgroundWorkTimes["end"]>["outcome"];
const OUTCOMES: ReadonlySet<string> = new Set<EndOutcome>(["completed", "failed", "stopped"]);
const isOutcome = (outcome: string): outcome is EndOutcome => OUTCOMES.has(outcome);

/** The work as the chat shows it, or null when nothing runs, the computer
 * refused, or it listed nothing. `nowMs` is on the clock the answer's times
 * are on: the computer's (`computerClock`). */
export function backgroundWorkView(
  answer: BackgroundWorkAnswer,
  nowMs: number,
): BackgroundWorkView | null {
  if (answer.outcome !== "listed") return null;
  const items = answer.items ?? [];
  const shown = backgroundWorkShown({ items, ended: answer.ended ?? [] });
  const rows = shown.flatMap((item) => {
    const times = itemTimes(item);
    return times ? [row(item, times, nowMs)] : [];
  });
  if (rows.length === 0) return null;
  const counts = { subagents: 0, workflows: 0, shells: 0, monitors: 0, ...answer.counts };
  return {
    summary: backgroundWorkTally(
      counts,
      rows.map((each) => each.status),
    )
      .map(({ status, n }) => t(SUMMARY_COPY[status], { n }))
      .join(" · "),
    rows,
    hidden: backgroundWorkHiddenCount(counts, items.length),
  };
}

/** The shared rule's view of one item, or null for an ended item whose
 * outcome a newer computer named and this phone cannot. */
function itemTimes(item: BackgroundWorkItem): BackgroundWorkTimes | null {
  const times = {
    startedUnixMs: item.started_unix_ms,
    lastActivityUnixMs: item.last_activity_unix_ms,
  };
  if (!item.end) return times;
  const { outcome, ended_unix_ms } = item.end;
  return isOutcome(outcome) ? { ...times, end: { outcome, endedUnixMs: ended_unix_ms } } : null;
}

function row(item: BackgroundWorkItem, times: BackgroundWorkTimes, nowMs: number): BackgroundWorkRow {
  const kind = t(KIND_COPY[item.kind] ?? "chat.backgroundWork.kind.other");
  const { status, atUnixMs } = backgroundWorkStanding(times);
  return {
    key: `${item.kind}:${item.id}`,
    status,
    label: item.label || kind,
    kind,
    when:
      atUnixMs === undefined
        ? t("chat.backgroundWork.runningFor", {
            elapsed: formatBackgroundWorkElapsed(nowMs - item.started_unix_ms, currentLanguage()),
          })
        : t(WHEN_COPY[status], { age: relativeTime(atUnixMs, nowMs) }),
  };
}
