// Settings → Storage: disk space used by agents' conversations per project
// and provider, beside each provider's own retention setting (#4898).
//
// Opening the page reads the backend's persisted snapshot first; only when no
// snapshot exists or it is older than 24 hours does it start one bounded walk
// at background priority. Only file sizes and dates are read, never contents.

import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { Folder } from "lucide-react";
import { useEffect, useSyncExternalStore } from "react";
import { useClockValue } from "@/components/spaces/useNowTick";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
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
	stoppedElapsedSeconds,
} from "@/lib/settings/conversationStorage";
import {
	getConversationStorageState,
	openConversationStorage,
	refreshConversationStorage,
	subscribeConversationStorage,
} from "@/lib/settings/conversationStorageStore";
import { showToast } from "@/lib/toast";
import { formatRelativeAge } from "@/lib/ui/relativeAge";
import { formatSize } from "@/lib/usage/systemResources";

function elapsedLabel(seconds: number): string {
	return seconds === 1
		? t("settings.storage.conversations.oneSecond")
		: t("settings.storage.conversations.manySeconds", { count: seconds });
}

function summaryText(
	snapshot: ConversationStorageSnapshot,
	cutoffDays: number,
): string {
	const parts = [
		snapshot.fileCount === 1
			? t("settings.storage.conversations.summaryOne", {
					size: formatSize(snapshot.totalBytes),
				})
			: t("settings.storage.conversations.summaryMany", {
					size: formatSize(snapshot.totalBytes),
					count: new Intl.NumberFormat(currentLang()).format(
						snapshot.fileCount,
					),
				}),
	];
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

function MeasuredAge({ measuredAtMs }: { measuredAtMs: number }) {
	const age = useClockValue((nowMs) => formatRelativeAge(measuredAtMs, nowMs));
	return (
		<p className="text-xs text-muted-foreground">
			{t("settings.storage.conversations.measuredAt", { age })}
		</p>
	);
}

function ConversationRow({ row }: { row: ConversationRowModel }) {
	return (
		<li className="flex min-w-0 flex-col gap-0.5 py-1.5 text-xs">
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
	const showGemini =
		retention.gemini.present &&
		retention.gemini.enabled &&
		Boolean(retention.gemini.maxAge);
	const noCleanupNames = providersWithoutCleanup.map(conversationProviderLabel);
	if (!showClaude && !showGemini && noCleanupNames.length === 0) return null;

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
			{showGemini && retention.gemini.maxAge ? (
				<p>
					{t("settings.storage.conversations.geminiRetention", {
						age: retention.gemini.maxAge,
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
}: {
	report: ConversationStorageReport;
	measuring: boolean;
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

	return (
		<div className="flex flex-col gap-3">
			{snapshot ? (
				<div className="flex flex-col gap-1">
					{snapshot.stoppedEarly ? (
						<p className="text-xs tabular-nums text-muted-foreground">
							{t("settings.storage.conversations.stoppedEarly", {
								size: formatSize(snapshot.totalBytes),
								time: elapsedLabel(stoppedElapsedSeconds(snapshot.elapsedMs)),
							})}
						</p>
					) : null}
					{empty ? (
						!snapshot.stoppedEarly ? (
							<p className="text-xs text-muted-foreground">
								{t("settings.storage.conversations.empty")}
							</p>
						) : null
					) : (
						<p className="text-xs tabular-nums text-foreground">
							{summaryText(snapshot, report.oldCutoffDays)}
						</p>
					)}
					{measuring ? (
						<p className="text-xs text-muted-foreground">
							{t("settings.storage.conversations.measuring")}
						</p>
					) : (
						<MeasuredAge measuredAtMs={snapshot.measuredAtMs} />
					)}
				</div>
			) : measuring ? (
				<p className="text-xs text-muted-foreground">
					{t("settings.storage.conversations.measuring")}
				</p>
			) : null}

			{rows.length > 0 ? (
				<ul className="flex flex-col divide-y divide-border/50">
					{rows.map((row) => (
						<ConversationRow key={row.key} row={row} />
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
	useEffect(() => {
		void openConversationStorage();
	}, []);

	const busy = state.status === "loading" || state.status === "measuring";
	const report = state.report;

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
					busy={busy}
					disabled={busy}
					onClick={() => void refreshConversationStorage()}
				/>
			</div>

			{state.status === "error" ? (
				<div className="flex flex-col gap-1">
					<p className="text-xs text-muted-foreground">
						{t("settings.storage.conversations.unavailable")}
					</p>
					<ErrorText className="text-xs">{state.message}</ErrorText>
				</div>
			) : null}

			{report ? (
				<SnapshotBody
					report={report}
					measuring={state.status === "measuring"}
				/>
			) : state.status === "loading" || state.status === "measuring" ? (
				<p className="text-xs text-muted-foreground">
					{t("settings.storage.conversations.measuring")}
				</p>
			) : null}
		</section>
	);
}
