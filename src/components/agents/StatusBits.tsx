import { useContext, useMemo } from "react";
import { cn } from "@/lib/utils";
import { EndlessMotion } from "@/components/ui/endless-motion";
import { Titled } from "@/components/ui/tooltip";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import {
  AGENT_STATUS_MARK,
  agentBreathStyle,
  agentStatusMarkData,
} from "@/lib/agents/agentStatusMark";
import { t } from "@/lib/i18n";

/** An agent's status dot — every surface's, drawn from the one state → mark
 *  table (agentStatusMark.ts) and its stylesheet (agent-status-mark.css):
 *  working green and breathing, a finished turn quiet, needs-you in the
 *  accent, error red, connecting half-filled and pulsing, exited hollow.
 *  Unread rings a live state the person has not looked at yet.
 *  - `still`: a summary standing for several agents keeps the colour and
 *    drops the motion.
 *  - `decorative`: the words beside the dot already name the state, so the
 *    dot is hidden from assistive tech and draws no tooltip.
 *  An undefined activity renders a colorless placeholder that only keeps row
 *  alignment — the non-agent-row contract Spaces rows relied on in the
 *  former SpaceRowDot. */
export function ActivityDot({
  activity,
  unread,
  still = false,
  decorative = false,
  className,
}: {
  activity: AgentDisplayState | undefined;
  unread?: boolean;
  still?: boolean;
  decorative?: boolean;
  className?: string;
}) {
  const movesSince = useContext(EndlessMotion);
  const data =
    activity &&
    agentStatusMarkData(activity, { still, held: movesSince === null });
  const breathing = data?.["data-agent-motion"] === "breathe";
  // Taken when the dot starts breathing, so a re-render keeps its phase.
  const breath = useMemo(
    () =>
      breathing
        ? agentBreathStyle(performance.now() - (movesSince ?? 0))
        : undefined,
    [breathing, movesSince],
  );
  const label = activity && !decorative ? activityLabel(activity) : undefined;
  return (
    <Titled title={label}>
      <span
        {...data}
        style={breath}
        className={cn(
          "agent-status-dot",
          activity &&
            activity !== "exited" &&
            unread &&
            // With more contrast the breath's stronger ring lies over this one.
            "ring-2 ring-ring/50 contrast-more:ring-foreground",
          className,
        )}
        aria-label={label}
        aria-hidden={decorative || undefined}
        role={label ? "img" : undefined}
      />
    </Titled>
  );
}

/** The words for a display state, from the same table as its mark. */
export function activityLabel(state: AgentDisplayState): string {
  return t(AGENT_STATUS_MARK[state].labelKey);
}

/** The words for an agent's display state where `error` is a failed turn
 * (Next Up rows, team lines, cards and unopened details, #4724). */
export function agentTurnStateLabel(state: AgentDisplayState): string {
  return state === "error"
    ? t("agents.chat.lifecycle.turn_failed")
    : activityLabel(state);
}
