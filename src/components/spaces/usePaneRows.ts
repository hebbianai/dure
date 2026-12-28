import { useEffect, useMemo, useSyncExternalStore } from "react";
import { useStableRows } from "@/components/common/useStableRows";
import { useSpaces } from "./useSpaces";
import type { PaneRow } from "./spacesRowTypes";
import { usePaneSubscription } from "./usePaneSubscription";
import { pinKeyOfPane } from "@/lib/agents/agentPin";
import { fileDraftKey } from "@/lib/files/fileTarget";
import {
	foldersAbove,
	normalizeSlashPath,
	pathBasename,
} from "@/lib/files/paths";
import { t } from "@/lib/i18n";
import { projectIndexFor } from "@/lib/spaces/projectIndex";
import { orderedPaneSlots, shellHasAgent, type PaneSlot } from "@/lib/spaces/paneLayoutOrder";
import { spacesPaneHoverKey } from "@/lib/spaces/spacesPaneHover";
import { reuseStableRows } from "@/lib/ui/stableRows";
import { selectedPaneFromLayout } from "@/lib/workspace/clientViewLayout";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { useHiddenFilePanes } from "@/lib/workspace/pane/hiddenFilePanesStore";
import { isPanePinned } from "@/lib/workspace/pane/panePin";
import { usePaneTitleOverrides } from "@/lib/workspace/pane/paneTitleOverrideStore";
import { useStore } from "@/store";
import type { useSpacesPaneState } from "./useSpacesPaneState";

type PaneState = ReturnType<typeof useSpacesPaneState>;

function useLayoutSlots({ desktops, activeDesktopId }: PaneState) {
	const listen = usePaneSubscription(activeDesktopId, true);
	const snapshot = useMemo(() => {
		let previous: readonly PaneSlot[] | undefined;
		let dirty = true;
		const subscribe = (notify: () => void) =>
			listen(() => {
				dirty = true;
				notify();
			});
		// React rechecks the snapshot during render and at commit. Serialize
		// the live grid only on layout/selection publications.
		const read = () => {
			if (!dirty && previous) return previous;
			const layouts = useStore.getState().layouts;
			const active = getDockview(activeDesktopId);
			const slots = desktops.flatMap(({ id }) => {
				const live = id === activeDesktopId ? active : undefined;
				return orderedPaneSlots(
					id,
					live ? live.toJSON() : layouts[id],
					live ? (live.activePanel?.id ?? null) : (selectedPaneFromLayout(layouts[id]) ?? undefined),
				);
			});
			previous = reuseStableRows(previous, slots);
			dirty = false;
			return previous;
		};
		return { read, subscribe };
	}, [desktops, activeDesktopId, listen]);
	return useSyncExternalStore(snapshot.subscribe, snapshot.read, snapshot.read);
}

/** Keep the shared session projection (including phone identity) independent
 * of desktop tools. Selection keys distinguish the same file in two Spaces. */
export function usePaneRows(state: PaneState) {
	const { agents, desktops, projects, pinnedPanes, sshHosts } = state;
	const sessions = useSpaces("pane");
	const slots = useLayoutSlots(state);
	const hiddenFiles = useHiddenFilePanes((s) => s.hidden);
	// A slot may have been reused while its old file was hidden. Only
	// retire the stale restore hint, never the pane now occupying the slot.
	useEffect(() => {
		for (const { fileKey, desktopId, panelId } of slots) {
			const record = hiddenFiles[panelId];
			if (
				record?.desktopId !== desktopId ||
				fileKey === fileDraftKey(record.file)
			)
				continue;
			const state = useHiddenFilePanes.getState();
			if (record === state.hidden[panelId]) state.clearHidden(panelId);
		}
	}, [slots, hiddenFiles]);
	const overrides = usePaneTitleOverrides((s) => s.overrides);
	const rows = useMemo(() => {
		const names = new Map(desktops.map((d) => [d.id, d.name]));
		const hosts = new Map(sshHosts.map((h) => [h.id, h.name]));
		const byAgent = new Map(agents.map((a) => [a.id, a]));
		const index = projectIndexFor(projects);
		const pending = new Map(
			sessions.map((row) => [spacesPaneHoverKey(row.desktopId, row.key), row]),
		);
		const result: PaneRow[] = [];
		const seen = new Set<string>();
		const add = (desktopId: string, panelId: string, slot?: PaneSlot) => {
			const key = spacesPaneHoverKey(desktopId, panelId);
			if (seen.has(key) || !names.has(desktopId)) return;
			seen.add(key);
			const session = pending.get(key);
			pending.delete(key);
			const hidden = hiddenFiles[panelId];
			const file =
				hidden?.desktopId === desktopId &&
				(!slot || slot.fileKey === fileDraftKey(hidden.file))
					? hidden.file
					: undefined;
			const component = slot ? slot.component : file ? "fileviewer" : "agent";
			const kind =
				component === "terminal"
					? "term"
					: component === "agent" || component === "ssh"
						? component
						: "tool";
			const path = file?.path ?? slot?.path;
			const agentId = session?.agentId ?? slot?.agentId;
			const agent = agentId ? byAgent.get(agentId) : undefined;
			const review = slot?.reviewAgentId
				? byAgent.get(slot.reviewAgentId)
				: undefined;
			const folder =
				path && (component === "fileviewer" || component === "mockup")
					? foldersAbove(path)[0]
					: path;
			const location = session?.cwd || slot?.cwd || review?.worktreePath || folder;
			const matched = location && index.resolveByCwd(location);
			const sourceHost = session?.hostId ?? file?.hostId ?? slot?.hostId;
			const project =
				index.byId.get(agent?.projectId ?? slot?.projectId ?? review?.projectId ?? "") ??
				(matched && matched.sshHostId === sourceHost ? matched : undefined);
			const hostId = sourceHost ?? project?.sshHostId;
			const cwd = location ?? project?.path ?? "";
			const fallback =
				kind === "term" || kind === "ssh"
					? t("common.terminal")
					: t("workspace.paneKind.other");
			const title =
				overrides[panelId]?.title ??
				session?.title ??
				slot?.title ??
				(path ? pathBasename(normalizeSlashPath(path)) : fallback);
			result.push({
				desktopId,
				desktopName: names.get(desktopId)!,
				agentId,
				provider: null,
				kind,
				component,
				cwd,
				relativePath: "",
				hostBuild: undefined,
				managedPromotion: "hidden",
				displayState: undefined,
				activityAt: undefined,
				detail: cwd,
				detailSource: "location",
				unread: false,
				...(file ? { hidden: true as const } : {}),
				...session,
				// A matching path alone cannot identify a project on another Host.
				projectId: project?.id,
				projectName: project?.name ?? "",
				branch: session?.branch ?? review?.branch ?? slot?.branch,
				hostId,
				hostLabel: hostId ? (hosts.get(hostId) ?? hostId) : session?.hostLabel ?? (cwd ? t("common.local") : ""),
				title,
				key,
				panelId,
				path,
				focused: slot?.focused,
				localShellRuntime: slot?.localShellRuntime && !agentId &&
					!shellHasAgent(agents, slot.sessionId, slot.workspaceId)
					? slot.localShellRuntime : undefined,
				sourceEpoch: slot?.sourceEpoch,
				sourceSessionId: slot?.sessionId,
				sourceWorkspaceId: slot?.workspaceId,
				pinned: isPanePinned(
					pinnedPanes,
					pinKeyOfPane(desktopId, panelId, agent),
				),
			});
		};
		for (const slot of slots) add(slot.desktopId, slot.panelId, slot);
		for (const row of pending.values()) add(row.desktopId, row.key);
		for (const [id, file] of Object.entries(hiddenFiles))
			add(file.desktopId, id);
		return result;
	}, [
		sessions,
		slots,
		hiddenFiles,
		overrides,
		desktops,
		pinnedPanes,
		agents,
		projects,
		sshHosts,
	]);
	return useStableRows(rows);
}
