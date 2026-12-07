import {
	projectStandaloneHmuxReplacementParams,
	sameStandaloneHmuxIdentity,
	standaloneTerminalBinding,
} from "@/lib/hmux/standalone/standaloneHmuxPaneSetProjection";
import { hmux } from "@/lib/ipc";
import {
	shellReplacementDigest,
	shellReplacementFolder,
} from "@/lib/terminal/shellReplacement";
import { currentTerminalDefaultColors } from "@/lib/theme/themePreference";
import { resolvePaneById } from "@/lib/workspace/dock";
import { dockPanelParameters } from "@/lib/workspace/dock/dockPanelParameters";
import { commitExplicitDockviewMutation } from "@/lib/workspace/dock/explicitDockviewCommit";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { useStore } from "@/store";

/** The parameters of the pane a standalone shell is restored in. */
export interface StandaloneShellPane {
	readonly readParameters: () => Record<string, unknown> | undefined;
	readonly persistParameters: (next: Record<string, unknown>) => void;
}

export type StandaloneShellRestore = "restored" | "settled";

/**
 * A standalone shell whose Host is gone comes back as a fresh shell in the
 * folder it was in, as a managed one does (#1334). Nothing the person ran in it
 * runs again. The creation is keyed by the gone shell and that folder, so the
 * automatic restart, the pane's own recovery and every window that shows the
 * pane get the same shell from Hmux. `settled`: the pane no longer shows
 * `source`.
 */
export async function restoreStandaloneShell(
	pane: StandaloneShellPane,
	source: { sessionId: string; workspaceId: string },
): Promise<StandaloneShellRestore> {
	const params = pane.readParameters();
	if (!params || !shows(params, source)) return "settled";
	const cwd = await shellReplacementFolder(
		params,
		useStore.getState().sessionCwd[source.sessionId],
	);
	const digest = await shellReplacementDigest([
		"standalone-shell-restore-v1",
		source.workspaceId,
		source.sessionId,
		cwd,
	]);
	const created = await hmux.createStandalone({
		operationId: `restore_shell_${digest}`,
		cwd,
		columns: 120,
		rows: 30,
		terminalDefaultColors: currentTerminalDefaultColors(),
	});
	useStore.getState().setHmuxSessionMetadata(created);
	const current = pane.readParameters();
	// Another window or control restored it first, with this same shell.
	if (current && shows(current, created)) return "restored";
	// The pane moved on meanwhile. Another pane on the same gone shell may
	// show this one, so it is left as it is.
	if (!current || !shows(current, source)) return "settled";
	pane.persistParameters(
		projectStandaloneHmuxReplacementParams(current, created, cwd),
	);
	return "restored";
}

function shows(
	params: Record<string, unknown>,
	identity: { sessionId: string; workspaceId: string },
): boolean {
	return sameStandaloneHmuxIdentity(
		standaloneTerminalBinding(params),
		identity,
	);
}

/** The pane `panelId` in this window, for a restore that runs outside it. It
 * is never activated. */
export async function standaloneShellPaneById(
	panelId: string,
): Promise<StandaloneShellPane> {
	const resolved = await resolvePaneById(panelId);
	const panel = () => {
		const found = resolved.api.getPanel(resolved.panelId);
		return found?.api.component === "terminal" ? found : undefined;
	};
	return {
		readParameters: () => {
			const found = panel();
			return found ? dockPanelParameters(found) : undefined;
		},
		persistParameters: (next) =>
			commitExplicitDockviewMutation({
				desktopId: resolved.desktopId,
				api: resolved.api,
				mutate: () => panel()?.api.updateParameters(next),
				targetChangedError: () =>
					new PaneCommandError(
						"pane_changed",
						`terminal pane ${panelId} changed before its shell came back`,
					),
			}),
	};
}
