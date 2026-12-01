// 분할 실행 — resolvePaneSplitTarget이 고른 대상으로 새 pane을 연다.
// 대상 결정(순수)과 여는 동작(dock 의존)을 갈라 둔 이유는, 탭 헤더·터미널
// 우클릭·단축키가 모두 같은 결정 함수를 쓰되 각자 쥔 api/desktopId로 열 수
// 있어야 하기 때문이다.

import type { DockviewApi } from "dockview-react";
import { t } from "@/lib/i18n";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { openOrFocusPanel } from "@/lib/workspace/dock/openOrFocusPanel";
import { createPaneId } from "@/lib/workspace/pane/paneIdentity";
import type { PanelPosition } from "@/lib/workspace/pane/panePlacement";
import type { PaneSplitTarget } from "@/lib/workspace/pane/paneSplitTarget";

export { paneSplitTargetForPanel } from "@/lib/workspace/pane/paneSplitFromParams";

/** Generic split reserves a pane; choosing its content owns session creation. */
export function openSplitLauncherOn(
	api: DockviewApi,
	target: PaneSplitTarget,
	position: PanelPosition,
): void {
	openOrFocusPanel({
		api,
		panelId: createPaneId(),
		component: "launcher",
		title: t("workspace.launcher.title"),
		params: {
			cwd: target.cwd,
			...(target.kind === "ssh" ? { hostId: target.hostId } : {}),
		},
		position,
	});
}

export function openSplitLauncherPanel(
	desktopId: string,
	target: PaneSplitTarget,
	position: PanelPosition,
): void {
	const api = getDockview(desktopId);
	if (api) openSplitLauncherOn(api, target, position);
}
