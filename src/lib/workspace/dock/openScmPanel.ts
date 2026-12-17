/** The source-control panes a Space can open: one Git panel per checkout and
 * one Diff Review per Agent worktree or standalone session. Each reuses the
 * pane already showing that target instead of opening a second one. */

import { pathBasename } from "@/lib/files/paths";
import { track } from "@/lib/ipc/telemetry";
import {
	gitPaneKey,
	gitPaneLocation,
	gitPaneParams,
} from "@/lib/scm/gitPaneTarget";
import type { RepositoryLocation } from "@/lib/scm/repositoryLocation";
import type { StandaloneDiffSource } from "@/lib/scm/review/diffReviewCapability";
import { newDiffReviewId } from "@/lib/scm/review/diffReviewTarget";
import {
	dockPanelParameters,
	dockPanelReference,
} from "@/lib/workspace/dock/dockPanelParameters";
import { dockviewRegistry as registry } from "@/lib/workspace/dock/dockRegistry";
import { openOrFocusPanel } from "@/lib/workspace/dock/openOrFocusPanel";
import { createPaneId } from "@/lib/workspace/pane/paneIdentity";
import { applyAutomaticPaneTitle } from "@/lib/workspace/pane/paneTitleOverrideStore";

/** Opens the Git panel of one checkout (branch, fetch/pull/push, changes,
 * commit), or focuses the one already showing it. A registered project's
 * root is the same checkout wherever it is opened from. The tab is titled
 * by the location's name, or by its folder when it has none. */
export function openGitPanel(desktopId: string, location: RepositoryLocation) {
	const api = registry.get(desktopId);
	if (!api) return;
	const key = gitPaneKey(location);
	const existing = api.panels.find((panel) => {
		const shown = gitPaneLocation(dockPanelReference(panel));
		return shown !== undefined && gitPaneKey(shown) === key;
	});
	if (!existing) track("git_panel_opened");
	openOrFocusPanel({
		api,
		panelId: existing?.id ?? createPaneId(),
		component: "git",
		title: `Git · ${location.name ?? pathBasename(location.path)}`,
		params: gitPaneParams(location),
	});
}

/** 에이전트 워크트리의 Diff Review 패널을 연다 — fork-point 대비 읽기 전용. */
export function openDiffPanel(
	desktopId: string,
	agentId: string,
	name: string,
) {
	const api = registry.get(desktopId);
	if (!api) return;
	const existing = api.panels.find((panel) => {
		const current = dockPanelReference(panel);
		return current.component === "diff" && current.params.agentId === agentId;
	});
	openOrFocusPanel({
		api,
		panelId: existing?.id ?? createPaneId(),
		component: "diff",
		title: `Diff · ${name}`,
		params: { agentId, reviewId: newDiffReviewId() },
		onExisting: (existing) => {
			const existingParams = dockPanelParameters(existing);
			if (typeof existingParams.reviewId !== "string") {
				existing.api.updateParameters({
					...existingParams,
					reviewId: newDiffReviewId(),
				});
			}
			// 에이전트가 개명된 뒤 다시 열면 탭 제목도 따라가야 한다.
			applyAutomaticPaneTitle(existing.api, `Diff · ${name}`);
		},
	});
}

/**
 * Captures a standalone session's folder, on this computer or on its SSH
 * Host, as the target of a read-only review, once. The review finds and
 * checks the worktree root where git runs, and the open pane does not follow
 * the session's later `cd`s.
 */
export function openSessionDiffPanel(
	desktopId: string,
	sessionId: string,
	{ cwd, hostId }: StandaloneDiffSource,
	name: string,
) {
	const api = registry.get(desktopId);
	if (!api || !cwd.trim()) return;
	const existing = api.panels.find((panel) => {
		const current = dockPanelReference(panel);
		return (
			current.component === "diff" &&
			current.params.agentId === undefined &&
			current.params.sessionId === sessionId
		);
	});
	const params = {
		cwd,
		...(hostId ? { hostId } : {}),
		sessionId,
		reviewId: newDiffReviewId(),
	};
	openOrFocusPanel({
		api,
		panelId: existing?.id ?? createPaneId(),
		component: "diff",
		title: `Diff · ${name}`,
		params,
		onExisting: (existing) => {
			existing.api.updateParameters({
				...dockPanelParameters(existing),
				...params,
			});
			applyAutomaticPaneTitle(existing.api, `Diff · ${name}`);
		},
	});
}
