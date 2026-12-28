// Settings → Storage: disk space used by agents' conversations per project
// and provider, beside each provider's own retention setting (#4898).
//
// Opening the page reads the backend's persisted snapshot first; only when no
// snapshot exists or it is older than 24 hours does it start one bounded walk
// at background priority. Only file sizes and dates are read, never contents.

import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { Folder } from "lucide-react";
import { useEffect, useState, useSyncExternalStore } from "react";
import { useClockValue } from "@/components/spaces/useNowTick";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { RefreshButton } from "@/components/ui/refresh-button";
import { currentLang, listOf, t } from "@/lib/i18n";
import type {
	ConversationStorageReport,
	ConversationStorageSnapshot,
	ProviderRetentionSettings,
} from "@/lib/ipc/dureStorage";
import {
	type ConversationRowModel,
	conversationProviderLabel,
	conversationRows,
	type GeminiRetentionAge,
	parseGeminiRetentionAge,
	stoppedElapsedSeconds,
} from "@/lib/settings/conversationStorage";
import {
	getConversationStorageState,
	type LastConversationRemoval,
	openConversationStorage,
	refreshConversationStorage,
	removeConversationStorageProject,
	subscribeConversationStorage,
} from "@/lib/settings/conversationStorageStore";
import { showToast } from "@/lib/toast";
import { formatRelativeAge } from "@/lib/ui/relativeAge";
import { formatSize } from "@/lib/usage/systemResources";
import { detectDesktopPlatform } from "@/lib/workspace/desktop/desktopPlatform";

function elapsedLabel(seconds: number): string {
	return seconds === 1
		? t("settings.storage.conversations.oneSecond")
		: t("settings.storage.conversations.manySeconds", { count: seconds });
}

function geminiAgeLabel(age: GeminiRetentionAge): string {
	if (age.unit === "day") {
		return age.count === 1
			? t("settings.storage.conversations.oneDay")
			: t("settings.storage.conversations.manyDays", { count: age.count });
	}
	return age.count === 1
		? t("settings.storage.conversations.oneHour")
		: t("settings.storage.conversations.manyHours", { count: age.count });
}

function summaryText(
	snapshot: ConversationStorageSnapshot,
	cutoffDays: number,
): string {
	const size = formatSize(snapshot.totalBytes);
	const count = new Intl.NumberFormat(currentLang()).format(snapshot.fileCount);
	let head: string;
	if (snapshot.stoppedEarly) {
		head =
			snapshot.fileCount === 0
				? t("settings.storage.conversations.summaryAtLeastEmpty", { size })
				: snapshot.fileCount === 1
					? t("settings.storage.conversations.summaryAtLeastOne", { size })
					: t("settings.storage.conversations.summaryAtLeastMany", {
							size,
							count,
						});
	} else {
		head =
			snapshot.fileCount === 1
				? t("settings.storage.conversations.summaryOne", { size })
				: t("settings.storage.conversations.summaryMany", { size, count });
	}
	const parts = [head];
	if (snapshot.oldBytes > 0) {
		parts.push(
			t("settings.storage.conversations.summaryOld", {
				size: formatSize(snapshot.oldBytes),
				days: cutoffDays,
			}),
		);
	}
	if (snapshot.helperBytes > 0) {
		parts.push(
			t("settings.storage.conversations.summaryHelpers", {
				size: formatSize(snapshot.helperBytes),
			}),
		);
	}
	return parts.join(" · ");
}

function MeasuredAge({
	measuredAtMs,
	stoppedAfterSeconds,
}: {
	measuredAtMs: number;
	stoppedAfterSeconds: number | null;
}) {
	const age = useClockValue((nowMs) => formatRelativeAge(measuredAtMs, nowMs));
	return (
		<p className="text-xs text-muted-foreground">
			{stoppedAfterSeconds === null
				? t("settings.storage.conversations.measuredAt", { age })
				: t("settings.storage.conversations.measuredStopped", {
						age,
						time: elapsedLabel(stoppedAfterSeconds),
					})}
		</p>
	);
}

function RemovalResultNotice({
	result,
}: {
	result: LastConversationRemoval;
}) {
	const countFmt = new Intl.NumberFormat(currentLang());
	const size = formatSize(result.freedBytes);
	const nothingElseHappened =
		result.removedConversations === 0 &&
		result.keptConversations === 0 &&
		result.failedConversations === 0 &&
		result.remainingConversations === 0 &&
		result.errors.length === 0;
	const removedLine =
		result.removedConversations > 0
			? result.removedConversations === 1
				? t("settings.storage.conversations.removedOne", {
						project: result.projectName,
						size,
					})
				: t("settings.storage.conversations.removedMany", {
						count: countFmt.format(result.removedConversations),
						project: result.projectName,
						size,
					})
			: nothingElseHappened && !result.unverifiedTerminals
				? t("settings.storage.conversations.removedNone", {
						project: result.projectName,
					})
				: null;
	const unverifiedLine = result.unverifiedTerminals
		? nothingElseHappened
			? t("settings.storage.conversations.unverifiedTerminalsNone")
			: t("settings.storage.conversations.unverifiedTerminalsPartial")
		: null;
	const remainingLine =
		result.remainingConversations > 0
			? result.remainingConversations === 1
				? t("settings.storage.conversations.remainingOne")
				: t("settings.storage.conversations.remainingMany", {
						count: countFmt.format(result.remainingConversations),
					})
			: null;
	const keptLine =
		result.keptConversations > 0
			? result.keptConversations === 1
				? t("settings.storage.conversations.keptOne")
				: t("settings.storage.conversations.keptMany", {
						count: countFmt.format(result.keptConversations),
					})
			: null;
	const failedMessage =
		result.errors.join("; ") || t("ipc.dureRun.requestFailed");
	const failedLine =
		result.failedConversations > 0
			? result.failedConversations === 1
				? t("settings.storage.conversations.removeFailedOne", {
						message: failedMessage,
					})
				: t("settings.storage.conversations.removeFailedMany", {
						count: countFmt.format(result.failedConversations),
						message: failedMessage,
					})
			: result.errors.length > 0
				? t("settings.storage.conversations.removeFailed", {
						message: failedMessage,
					})
				: null;
	if (
		!removedLine &&
		!unverifiedLine &&
		!remainingLine &&
		!keptLine &&
		!failedLine
	) {
		return null;
	}
	return (
		<div
			role="status"
			className="flex flex-col gap-1 text-xs text-muted-foreground"
		>
			{removedLine ? <p>{removedLine}</p> : null}
			{unverifiedLine ? <p>{unverifiedLine}</p> : null}
			{remainingLine ? <p>{remainingLine}</p> : null}
			{keptLine ? <p>{keptLine}</p> : null}
			{failedLine ? (
				<ErrorText className="text-xs">{failedLine}</ErrorText>
			) : null}
		</div>
	);
}

function ConversationRow({
	row,
	allowRemoval,
	busy,
	confirming,
	anyConfirming,
	onRequestRemove,
	onCancelRemove,
	onConfirmRemove,
}: {
	row: ConversationRowModel;
	allowRemoval: boolean;
	busy: boolean;
	confirming: boolean;
	anyConfirming: boolean;
	onRequestRemove: (projectId: string) => void;
	onCancelRemove: () => void;
	onConfirmRemove: (projectId: string, projectName: string) => void;
}) {
	const canRemove =
		allowRemoval &&
		row.projectId !== null &&
		row.oldSize !== null &&
		row.oldConversationCount > 0 &&
		row.oldProviderIds.length > 0;
	const confirmQuestion =
		canRemove && confirming
			? row.oldConversationCount === 1
				? t("settings.storage.conversations.confirmOne", {
						project: row.name,
						size: row.oldSize,
						providers: listOf(row.oldProviderLabels),
					})
				: t("settings.storage.conversations.confirmMany", {
						count: new Intl.NumberFormat(currentLang()).format(
							row.oldConversationCount,
						),
						project: row.name,
						size: row.oldSize,
						providers: listOf(row.oldProviderLabels),
					})
			: null;

	return (
		<li className="flex min-w-0 flex-col gap-2 py-2 text-xs">
			<div className="flex min-w-0 items-center justify-between gap-3">
				<div className="flex min-w-0 flex-1 flex-col gap-0.5">
					<p className="min-w-0 tabular-nums text-foreground">
						<span className="font-medium">{row.name}</span>
						<span className="text-muted-foreground">{" · "}</span>
						<span>{row.size}</span>
						{row.oldSize ? (
							<span className="text-muted-foreground">
								{" · "}
								{t("settings.storage.conversations.oldShort", {
									size: row.oldSize,
								})}
							</span>
						) : null}
						{row.providersBreakdown ? (
							<span className="text-muted-foreground">
								{" · "}
								{row.providersBreakdown}
							</span>
						) : null}
					</p>
					{row.subtitle ? (
						<p className="text-[11px] text-muted-foreground">{row.subtitle}</p>
					) : null}
				</div>
				{canRemove && !confirming ? (
					<Button
						variant="outline"
						className="h-7 shrink-0 rounded-md px-2.5 text-xs tabular-nums"
						disabled={busy || anyConfirming}
						onClick={() => {
							if (row.projectId) onRequestRemove(row.projectId);
						}}
					>
						{t("settings.storage.conversations.removeOld", {
							size: row.oldSize,
						})}
					</Button>
				) : null}
			</div>
			{confirmQuestion && row.projectId ? (
				<InlineConfirmRow
					wholeQuestion
					question={confirmQuestion}
					confirmLabel={t("settings.storage.conversations.remove")}
					busy={busy}
					onCancel={onCancelRemove}
					onConfirm={() => {
						if (row.projectId) onConfirmRemove(row.projectId, row.name);
					}}
				/>
			) : null}
		</li>
	);
}

function ProviderRetentionNotes({
	retention,
	providersWithoutCleanup,
}: {
	retention: ProviderRetentionSettings;
	providersWithoutCleanup: readonly string[];
}) {
	const showClaude = retention.claude.present;
	const geminiAge =
		retention.gemini.present && retention.gemini.enabled
			? parseGeminiRetentionAge(retention.gemini.maxAge)
			: null;
	const noCleanupNames = providersWithoutCleanup.map(conversationProviderLabel);
	if (!showClaude && !geminiAge && noCleanupNames.length === 0) return null;

	return (
		<div className="flex flex-col gap-2 pt-1 text-xs text-muted-foreground">
			{showClaude ? (
				<div className="flex flex-wrap items-center justify-between gap-2">
					<p className="min-w-0 flex-1">
						{retention.claude.cleanupPeriodDays === 0
							? t("settings.storage.conversations.claudeDisabled")
							: t("settings.storage.conversations.claudeRetention", {
									days: retention.claude.cleanupPeriodDays,
								})}
					</p>
					{retention.claude.settingsPath ? (
						<Button
							variant="outline"
							className="h-7 shrink-0 gap-1.5 rounded-md px-2.5 text-xs"
							onClick={() => {
								if (!retention.claude.settingsPath) return;
								void revealItemInDir(retention.claude.settingsPath).catch(() =>
									showToast(t("common.openFailedPathMissing")),
								);
							}}
						>
							<Folder className="size-3" />
							{t("settings.storage.conversations.showClaudeSettings")}
						</Button>
					) : null}
				</div>
			) : null}
			{geminiAge ? (
				<p>
					{t("settings.storage.conversations.geminiRetention", {
						age: geminiAgeLabel(geminiAge),
					})}
				</p>
			) : null}
			{noCleanupNames.length > 0 ? (
				<p>
					{noCleanupNames.length === 1
						? t("settings.storage.conversations.noCleanupOne", {
								provider: noCleanupNames[0],
							})
						: t("settings.storage.conversations.noCleanupMany", {
								providers: listOf(noCleanupNames),
							})}
				</p>
			) : null}
		</div>
	);
}

function SnapshotBody({
	report,
	measuring,
	removingProjectName,
	lastRemoval,
	busy,
	confirmingProjectId,
	onRequestRemove,
	onCancelRemove,
	onConfirmRemove,
}: {
	report: ConversationStorageReport;
	measuring: boolean;
	removingProjectName: string | null;
	lastRemoval: LastConversationRemoval | undefined;
	busy: boolean;
	confirmingProjectId: string | null;
	onRequestRemove: (projectId: string) => void;
	onCancelRemove: () => void;
	onConfirmRemove: (projectId: string, projectName: string) => void;
}) {
	const { snapshot } = report;
	const rows = snapshot
		? conversationRows(snapshot, {
				name: t("settings.storage.conversations.otherTitle"),
				subtitle: t("settings.storage.conversations.otherDesc"),
			})
		: [];
	const empty =
		snapshot !== null && snapshot.totalBytes === 0 && snapshot.fileCount === 0;
	const allowRemoval =
		snapshot !== null &&
		!snapshot.stoppedEarly &&
		detectDesktopPlatform() !== "windows";
	const activeConfirmProjectId =
		allowRemoval &&
		rows.some(
			(row) =>
				row.projectId !== null &&
				row.projectId === confirmingProjectId &&
				row.oldSize !== null &&
				row.oldConversationCount > 0 &&
				row.oldProviderIds.length > 0,
		)
			? confirmingProjectId
			: null;

	return (
		<div className="flex flex-col gap-3">
			{snapshot ? (
				<div className="flex flex-col gap-1">
					{empty && !snapshot.stoppedEarly ? (
						<p className="text-xs text-muted-foreground">
							{t("settings.storage.conversations.empty")}
						</p>
					) : (
						<p className="text-xs tabular-nums text-foreground">
							{summaryText(snapshot, report.oldCutoffDays)}
						</p>
					)}
					{removingProjectName ? (
						<p className="text-xs text-muted-foreground">
							{t("settings.storage.conversations.removing", {
								project: removingProjectName,
							})}
						</p>
					) : measuring ? (
						<p className="text-xs text-muted-foreground">
							{t("settings.storage.conversations.measuring")}
						</p>
					) : (
						<MeasuredAge
							measuredAtMs={snapshot.measuredAtMs}
							stoppedAfterSeconds={
								snapshot.stoppedEarly
									? stoppedElapsedSeconds(snapshot.elapsedMs)
									: null
							}
						/>
					)}
				</div>
			) : measuring ? (
				<p className="text-xs text-muted-foreground">
					{t("settings.storage.conversations.measuring")}
				</p>
			) : null}

			{lastRemoval ? <RemovalResultNotice result={lastRemoval} /> : null}

			{rows.length > 0 ? (
				<ul className="flex flex-col divide-y divide-border/50">
					{rows.map((row) => (
						<ConversationRow
							key={row.key}
							row={row}
							allowRemoval={allowRemoval}
							busy={busy}
							confirming={
								row.projectId !== null &&
								row.projectId === activeConfirmProjectId
							}
							anyConfirming={activeConfirmProjectId !== null}
							onRequestRemove={onRequestRemove}
							onCancelRemove={onCancelRemove}
							onConfirmRemove={onConfirmRemove}
						/>
					))}
				</ul>
			) : null}

			<ProviderRetentionNotes
				retention={report.retention}
				providersWithoutCleanup={snapshot?.providersWithoutCleanup ?? []}
			/>
		</div>
	);
}

export function ConversationStorageSection() {
	const state = useSyncExternalStore(
		subscribeConversationStorage,
		getConversationStorageState,
	);
	const [confirmingProjectId, setConfirmingProjectId] = useState<string | null>(
		null,
	);
	useEffect(() => {
		void openConversationStorage();
	}, []);

	const busy =
		state.status === "loading" ||
		state.status === "measuring" ||
		state.status === "removing";
	const report = state.report;
	const lastRemoval = "lastRemoval" in state ? state.lastRemoval : undefined;
	const removingProjectName =
		state.status === "removing" ? state.removingProjectName : null;

	return (
		<section
			data-slot="conversation-storage"
			className="flex w-full flex-col gap-4 border-t border-border py-8"
		>
			<div className="flex items-start justify-between gap-2">
				<div className="flex min-w-px flex-1 flex-col gap-1.5">
					<p className="text-sm font-medium text-foreground">
						{t("settings.storage.conversations.title")}
					</p>
					<p className="text-xs text-muted-foreground">
						{t("settings.storage.conversations.desc")}
					</p>
				</div>
				<RefreshButton
					busy={state.status === "loading" || state.status === "measuring"}
					disabled={busy || confirmingProjectId !== null}
					onClick={() => {
						setConfirmingProjectId(null);
						void refreshConversationStorage();
					}}
				/>
			</div>

			{state.status === "error" ? (
				<ErrorText className="text-xs">
					{state.errorKind === "remove"
						? t("settings.storage.conversations.removeFailed", {
								message: state.message,
							})
						: t("settings.storage.conversations.measureFailed", {
								message: state.message,
							})}
				</ErrorText>
			) : null}

			{report ? (
				<SnapshotBody
					report={report}
					measuring={state.status === "measuring"}
					removingProjectName={removingProjectName}
					lastRemoval={lastRemoval}
					busy={busy}
					confirmingProjectId={confirmingProjectId}
					onRequestRemove={(projectId) => setConfirmingProjectId(projectId)}
					onCancelRemove={() => setConfirmingProjectId(null)}
					onConfirmRemove={(projectId, projectName) => {
						setConfirmingProjectId(null);
						void removeConversationStorageProject(projectId, projectName);
					}}
				/>
			) : state.status === "loading" || state.status === "measuring" ? (
				<p className="text-xs text-muted-foreground">
					{t("settings.storage.conversations.measuring")}
				</p>
			) : null}
		</section>
	);
}
