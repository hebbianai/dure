import { useEffect, useRef, useState } from "react";
import { LoadingStatus, PanelStatus } from "@/components/common/PanelStatus";
import { RecentSessionRemoteResumeDialog } from "@/components/sessions/RecentSessionRemoteResumeDialog";
import { RecentWorkSection } from "@/components/sessions/RecentWorkSection";
import { SessionsViewOptionsMenu } from "@/components/sessions/SessionsViewOptionsMenu";
import { useRecentSessionsList } from "@/components/sessions/useRecentSessionsList";
import { useSessionsPaneState } from "@/components/sessions/useSessionsPaneState";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { RefreshButton } from "@/components/ui/refresh-button";
import { SidebarScrollArea } from "@/components/ui/scroll-area";
import { SearchField } from "@/components/ui/search-field";
import { t } from "@/lib/i18n";
import { refreshRecentSessionHistory } from "@/lib/sessions/recentSessionHistoryResource";
import {
	foldRecentSessionGroups,
	recentSessionsFoldAvailability,
} from "@/lib/sessions/recentSessionsViewProjection";
import type { RecentSessionRegistrationDecision } from "@/lib/sessions/recentWork";
import { useWorkImportSessionStore } from "@/lib/work/workImportSessionStore";

function WorkImportSessionDialogBody({
	initialQuery,
	resetKey,
	onOpened,
	onRegistrationDecision,
}: {
	initialQuery: string;
	resetKey: number;
	onOpened(): void;
	onRegistrationDecision(decision: RecentSessionRegistrationDecision): void;
}) {
	const { sessionsViewOptions, setSessionsViewOptions } =
		useSessionsPaneState();
	const [search, setSearch] = useState(initialQuery);
	const [openGroups, setOpenGroups] = useState<
		Readonly<Record<string, boolean>>
	>({});
	const list = useRecentSessionsList({
		query: search,
		viewOptions: sessionsViewOptions,
	});
	const latestHostsRef = useRef(list.sshHosts);
	latestHostsRef.current = list.sshHosts;
	const latestViewOptionsRef = useRef(sessionsViewOptions);
	latestViewOptionsRef.current = sessionsViewOptions;
	const appliedResetKeyRef = useRef<number | null>(null);

	useEffect(() => {
		if (appliedResetKeyRef.current === resetKey) return;
		appliedResetKeyRef.current = resetKey;
		setSearch(initialQuery);
		setOpenGroups({});
		if (initialQuery.trim()) {
			const current = latestViewOptionsRef.current;
			if (current.paneFilter !== "all") {
				setSessionsViewOptions({ ...current, paneFilter: "all" });
			}
			void refreshRecentSessionHistory(latestHostsRef.current);
		}
	}, [initialQuery, resetKey, setSessionsViewOptions]);

	const groups = list.projection.groups;
	const fold = recentSessionsFoldAvailability(
		groups,
		openGroups,
		sessionsViewOptions.groupBy !== "none" && !search.trim(),
	);

	return (
		<>
			<div className="flex shrink-0 items-center gap-1.5">
				<SearchField
					className="min-w-0 flex-1"
					value={search}
					onChange={(event) => setSearch(event.target.value)}
					onClear={() => setSearch("")}
					placeholder={t("sessions.list.searchPlaceholder")}
					inputClassName="h-8"
				/>
				<SessionsViewOptionsMenu
					value={sessionsViewOptions}
					onChange={setSessionsViewOptions}
					canExpandAll={fold.canExpandAll}
					canCollapseAll={fold.canCollapseAll}
					onExpandAll={() =>
						setOpenGroups((current) =>
							foldRecentSessionGroups(current, groups, "expand"),
						)
					}
					onCollapseAll={() =>
						setOpenGroups((current) =>
							foldRecentSessionGroups(current, groups, "collapse"),
						)
					}
				/>
				<RefreshButton
					busy={list.loading}
					disabled={list.loading}
					onClick={() => void refreshRecentSessionHistory(list.sshHosts)}
				/>
			</div>

			{list.bootstrapping ? (
				<LoadingStatus className="min-h-48 flex-1" />
			) : (
				<SidebarScrollArea
					edgeFade
					className="min-h-0 flex-1"
					viewportClassName="max-h-[min(56vh,28rem)] px-1 pb-2"
				>
					{list.hasContent ? (
						<RecentWorkSection
							list={list}
							query={search}
							viewOptions={sessionsViewOptions}
							openGroups={openGroups}
							onToggleGroup={(groupId, openGroup) =>
								setOpenGroups((current) => ({
									...current,
									[groupId]: openGroup,
								}))
							}
							onRegistrationDecision={onRegistrationDecision}
							onOpened={onOpened}
						/>
					) : (
						<PanelStatus size="xs" className="py-8">
							{search.trim()
								? t("sessions.list.searchEmpty")
								: t("sessions.recent.empty")}
						</PanelStatus>
					)}
				</SidebarScrollArea>
			)}
		</>
	);
}

/** Focused Work modal for browsing and resuming external or unmanaged past
 * CLI sessions (Claude Code, Codex, Gemini; local or SSH) (#4620). */
export function WorkImportSessionDialog({
	open,
	onOpenChange,
	initialQuery = "",
	resetKey = 0,
}: {
	open: boolean;
	onOpenChange(open: boolean): void;
	initialQuery?: string;
	resetKey?: number;
}) {
	const [remoteResumeDecision, setRemoteResumeDecision] =
		useState<RecentSessionRegistrationDecision>();

	useEffect(() => {
		if (!open) setRemoteResumeDecision(undefined);
	}, [open]);

	const close = () => {
		setRemoteResumeDecision(undefined);
		onOpenChange(false);
	};

	return (
		<>
			<Dialog
				open={open}
				onOpenChange={(next) => {
					if (!next && remoteResumeDecision) return;
					onOpenChange(next);
				}}
			>
				<DialogContent
					dismiss={remoteResumeDecision ? "none" : "all"}
					className="flex max-h-[min(78vh,40rem)] flex-col gap-3 overflow-hidden sm:max-w-lg"
				>
					<DialogHeader>
						<DialogTitle>{t("work.importSession.title")}</DialogTitle>
						<DialogDescription>
							{t("work.importSession.description")}
						</DialogDescription>
					</DialogHeader>
					{open && (
						<WorkImportSessionDialogBody
							initialQuery={initialQuery}
							resetKey={resetKey}
							onOpened={close}
							onRegistrationDecision={setRemoteResumeDecision}
						/>
					)}
				</DialogContent>
			</Dialog>
			<RecentSessionRemoteResumeDialog
				decision={remoteResumeDecision}
				onClose={() => setRemoteResumeDecision(undefined)}
				onOpened={close}
			/>
		</>
	);
}

/** Store-connected host rendered once in the main window shell. */
export function WorkImportSessionDialogHost() {
	const open = useWorkImportSessionStore((state) => state.open);
	const initialQuery = useWorkImportSessionStore((state) => state.initialQuery);
	const nonce = useWorkImportSessionStore((state) => state.nonce);
	const closeDialog = useWorkImportSessionStore((state) => state.closeDialog);

	return (
		<WorkImportSessionDialog
			open={open}
			onOpenChange={(next) => {
				if (!next) closeDialog();
			}}
			initialQuery={initialQuery}
			resetKey={nonce}
		/>
	);
}
