// Store wiring for the next-up chip: the list, its shortcut and where each
// row leads. The chip itself only renders what these hooks return; each
// row's own facts come from useAgentRowFacts. A manager's team line reads
// the same order and the same row destinations.
import { useMemo } from "react";
import { useShallow } from "zustand/react/shallow";
import type { AgentRowPlacement } from "@/components/agents/useAgentRowFacts";
import { useNeedsPerson, useWorkNeedsPerson } from "@/components/agents/useNeedsPerson";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { NeedsPersonMap } from "@/lib/agents/needsPerson";
import {
	deriveNextUp,
	type NextUp,
	nextUpAgentFacts,
	nextUpEntry,
	nextUpRowPlacement,
} from "@/lib/agents/nextUp";
import { agentRevealTargets, goToNextUp } from "@/lib/agents/nextUpNavigation";
import { useCatalogShortcuts } from "@/lib/settings/catalogShortcuts";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { withWaitingSchedules } from "@/lib/work/workNeedsPerson";
import { useHiddenPanes } from "@/lib/workspace/pane/hiddenPanesStore";
import { useStore } from "@/store";

/** `resultsSinceMs`: a surface whose result window is a moment (the Work
 * view's local day) rather than Next up's "not looked at yet". A manager's
 * team line reads it, in the agent's own conversation: every agent the
 * needs-person authority holds. */
export function useNextUp(resultsSinceMs?: number): NextUp {
	return useNextUpOf(useNeedsPerson(), resultsSinceMs);
}

/** Next up as the chip lists it. It leads to Work's rows, and the Dock
 * counts it, so it waits on what they wait on (`useWorkNeedsPerson`), and on
 * the schedules that wait. */
export function useWorkNextUp(): NextUp {
	const needs = useWorkNeedsPerson();
	const schedules = useFailedStarts((state) => state.schedules);
	const agents = useStore((state) => state.agents);
	return useNextUpOf(
		useMemo(() => withWaitingSchedules(needs, schedules, agents.map(({ id }) => id)), [needs, schedules, agents]),
	);
}

function useNextUpOf(needsPerson: NeedsPersonMap, resultsSinceMs?: number): NextUp {
	const agentIds = useStore(
		useShallow((state) => state.agents.map((agent) => agent.id)),
	);
	const facts = useAgentAttention(
		useShallow((state) => ({
			displayStates: state.displayStates,
			turns: state.turns,
			readMarks: state.readMarks,
			watchedFinishes: state.watchedFinishes,
			episodeKinds: state.episodeKinds,
			episodeAt: state.episodeAt,
		})),
	);
	return useMemo(
		() => deriveNextUp({ agentIds, needsPerson, ...facts }, resultsSinceMs),
		[agentIds, needsPerson, facts, resultsSinceMs],
	);
}

/** Where one agent stands, for its row: why a person is needed, or a result
 * in the surface's window, as Next up reports it; otherwise its display state
 * alone. Next up's window is results not looked at yet; `resultsSinceMs`
 * lists results since that moment, and only the ones nobody has looked at
 * keep the unread ring. */
export function useAgentAttentionPlacement(
	agentId: string,
	resultsSinceMs?: number,
): AgentRowPlacement {
	const needsPerson = useNeedsPerson();
	const facts = useAgentAttention(
		useShallow((state) => nextUpAgentFacts({ ...state, needsPerson }, agentId)),
	);
	const entry = nextUpEntry(
		agentId,
		facts,
		resultsSinceMs === undefined ? undefined : { sinceMs: resultsSinceMs },
	);
	if (!entry) return facts.state ? { state: facts.state } : {};
	return entry.reason === "result"
		? { ...nextUpRowPlacement(entry), unread: facts.unread }
		: nextUpRowPlacement(entry);
}

/** The shortcut walks the same order the list shows. With nothing waiting the
 * key is left alone rather than swallowed by a command that cannot act. */
export function useNextUpShortcut(): void {
	useCatalogShortcuts("capture", [
		{ id: "go-to-next-up", yieldTo: ["terminal-first"], run: () => goToNextUp() },
	]);
}

/** Where revealing each listed agent lands, read once per change rather than
 * once per row; pass a memoized list. */
export function useAgentRevealTargets(
	agentIds: readonly string[],
): ReturnType<typeof agentRevealTargets> {
	const activeSpaceId = useStore((state) => state.activeSpaceId);
	const spaces = useStore((state) => state.spaces);
	const layouts = useStore((state) => state.layouts);
	const hidden = useHiddenPanes((state) => state.hidden);
	return useMemo(
		() =>
			agentRevealTargets(agentIds, {
				activeSpaceId,
				spaces,
				layouts,
				hidden,
			}),
		[agentIds, activeSpaceId, spaces, layouts, hidden],
	);
}

/** The Space each listed agent's row leads to, named only when going there
 * leaves the Space on screen. With `"pane"`, for a list shown in front of
 * the Spaces deck (the Work view): the Space that holds the agent's pane,
 * the active one included, and none for an agent without a pane. Pass a
 * memoized list. */
export function useAgentRevealSpaceNames(
	agentIds: readonly string[],
	named: "elsewhere" | "pane" = "elsewhere",
): ReadonlyMap<string, string> {
	const activeSpaceId = useStore((state) => state.activeSpaceId);
	const spaces = useStore((state) => state.spaces);
	const targets = useAgentRevealTargets(agentIds);
	return useMemo(() => {
		const names = new Map<string, string>();
		for (const [agentId, target] of targets) {
			if (
				named === "pane"
					? target.kind !== "pane"
					: target.desktopId === activeSpaceId
			) {
				continue;
			}
			const name = spaces.find((space) => space.id === target.desktopId)?.name;
			if (name) names.set(agentId, name);
		}
		return names;
	}, [targets, activeSpaceId, spaces, named]);
}
