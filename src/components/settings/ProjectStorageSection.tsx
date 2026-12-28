// Settings → Storage: build output and finished Run worktrees per local
// project (#623, #1235).
//
// For each project one list shows every worktree once: what removing a
// finished one frees and why it can go, or the build output a kept one holds
// and why it stays. The backend's checkout authority decides which worktrees
// Dure created and which are safe to remove; this lists its answer and asks
// once, in place, before removing them with plain `git worktree remove`.

import { useEffect, useId, useState, useSyncExternalStore } from "react";
import { useLocalRepositoryProjects } from "@/components/scm/useLocalRepositoryProjects";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { RefreshButton } from "@/components/ui/refresh-button";
import { Switch } from "@/components/ui/switch";
import { t } from "@/lib/i18n";
import {
	type StorageRow,
	type StorageRowStatus,
	storageRows,
} from "@/lib/scm/worktrees/storageRows";
import {
	buildOutputBytes,
	ignoredFilesWorktrees,
	isLowDiskSpace,
	removableBytes,
	removableWorktrees,
	shouldOfferWorktreeAutoRemove,
	type VolumeSpace,
	volumesOf,
	type WorktreeAutoRemoveProjectState,
	type WorktreeIgnoredFiles,
	type WorktreeReclaimHold,
	type WorktreeReclaimSummary,
} from "@/lib/scm/worktrees/worktreeReclaim";
import {
	dismissProjectWorktreeAutoRemoveOffer,
	getWorktreeReclaimState,
	inspectProjectStorage,
	loadWorktreeAutoRemove,
	type ProjectWorktreeReclaim,
	reclaimIgnoredProjectWorktrees,
	reclaimProjectWorktrees,
	setProjectWorktreeAutoRemove,
	subscribeWorktreeReclaim,
} from "@/lib/scm/worktrees/worktreeReclaimStore";
import { momentLabel } from "@/lib/ui/moment";
import { formatBytes } from "@/lib/usage/systemResources";
import { cn } from "@/lib/utils";
import type { Project } from "@/types";

function holdLabel(
	hold: WorktreeReclaimHold,
	ignoredFiles?: WorktreeIgnoredFiles,
): string {
	switch (hold) {
		case "in_use":
			return t("settings.storage.worktrees.hold.inUse");
		case "locked":
			return t("settings.storage.worktrees.hold.locked");
		case "contains_checkout":
			return t("settings.storage.worktrees.hold.containsCheckout");
		case "dirty":
			return t("settings.storage.worktrees.hold.dirty");
		case "detached_unreachable":
			return t("settings.storage.worktrees.hold.detachedUnreachable");
		case "ignored_files":
			if (!ignoredFiles || ignoredFiles.entries.length === 0) {
				return t("settings.storage.worktrees.hold.ignoredFilesFallback");
			}
			return ignoredFiles.more > 0
				? t("settings.storage.worktrees.hold.ignoredFilesMore", {
						files: ignoredFiles.entries.join(", "),
						count: ignoredFiles.more,
					})
				: t("settings.storage.worktrees.hold.ignoredFiles", {
						files: ignoredFiles.entries.join(", "),
					});
		default:
			return t("settings.storage.worktrees.hold.unavailable");
	}
}

function SummaryText({
	summary,
	scan,
}: {
	summary: WorktreeReclaimSummary;
	scan?: {
		checkouts: {
			instance: { instanceToken: string };
			branch: string | null;
		}[];
	};
}) {
	const nameFor = (token: string, fallbackPath: string): string => {
		const matched = scan?.checkouts.find(
			(checkout) => checkout.instance.instanceToken === token,
		);
		if (!matched) return fallbackPath;
		return matched.branch ?? t("settings.storage.worktrees.detached");
	};
	return (
		<div
			role="status"
			className="flex flex-col gap-1 text-xs text-muted-foreground"
		>
			{summary.removed > 0 ? (
				<p>
					{summary.removed === 1
						? t("settings.storage.worktrees.removedOne", {
								size: formatBytes(summary.freedBytes),
							})
						: t("settings.storage.worktrees.removedMany", {
								count: summary.removed,
								size: formatBytes(summary.freedBytes),
							})}
				</p>
			) : null}
			{summary.kept.map(({ instance, hold, ignoredFiles }) => (
				<p key={instance.instanceToken}>
					{hold === "ignored_files"
						? t("settings.storage.worktrees.keptIgnoredChanged", {
								name: nameFor(instance.instanceToken, instance.canonicalPath),
							})
						: t("settings.storage.worktrees.keptChanged", {
								path: instance.canonicalPath,
								reason: holdLabel(hold, ignoredFiles),
							})}
				</p>
			))}
			{summary.failed.map(({ instance, message }) => (
				<ErrorText key={instance.instanceToken} className="text-xs">
					{t("settings.storage.worktrees.failed", {
						path: instance.canonicalPath,
						message,
					})}
				</ErrorText>
			))}
		</div>
	);
}

function statusLabel(status: StorageRowStatus): string {
	switch (status.kind) {
		case "removable":
			return status.reason === "merged"
				? t("settings.storage.worktrees.reason.merged")
				: t("settings.storage.worktrees.reason.noSession");
		case "kept":
			return holdLabel(status.hold, status.ignoredFiles);
		case "notCreated":
			return t("settings.storage.worktrees.notCreated");
		case "main":
			return "";
	}
}

function rowName(row: StorageRow): string {
	if (row.status.kind === "main")
		return t("settings.storage.worktrees.mainCheckout");
	return row.branch ?? t("settings.storage.worktrees.detached");
}

function WorktreeRow({ row }: { row: StorageRow }) {
	return (
		<li className="flex min-w-0 items-baseline gap-3 py-1 text-xs">
			<span className="min-w-0 flex-1">
				<span className="block truncate text-foreground">{rowName(row)}</span>
				{row.path ? (
					<span
						className="block truncate font-mono text-muted-foreground/80"
						data-selectable
					>
						{row.path}
					</span>
				) : null}
			</span>
			<span className="shrink-0 tabular-nums text-muted-foreground">
				{row.sizeBytes === null ? "" : formatBytes(row.sizeBytes)}
			</span>
			<span
				className={cn(
					"max-w-72 shrink-0 text-right [overflow-wrap:anywhere]",
					row.status.kind === "removable"
						? "text-foreground"
						: "text-muted-foreground",
				)}
			>
				{statusLabel(row.status)}
			</span>
		</li>
	);
}

/** Every worktree once; a thin divider names the ones that stay. */
function WorktreeList({ rows }: { rows: StorageRow[] }) {
	const removable = rows.filter((row) => row.status.kind === "removable");
	const rest = rows.filter((row) => row.status.kind !== "removable");
	return (
		<div className="flex flex-col">
			{removable.length > 0 ? (
				<ul>
					{removable.map((row) => (
						<WorktreeRow key={row.key} row={row} />
					))}
				</ul>
			) : null}
			{rest.length > 0 ? (
				<>
					{removable.length > 0 ? (
						<div className="mt-1.5 mb-0.5 flex items-center gap-2 text-[11px] text-muted-foreground">
							<span>{t("settings.storage.worktrees.keptDivider")}</span>
							<span aria-hidden="true" className="h-px flex-1 bg-border" />
						</div>
					) : null}
					<ul>
						{rest.map((row) => (
							<WorktreeRow key={row.key} row={row} />
						))}
					</ul>
				</>
			) : null}
		</div>
	);
}

function statusText(entry: ProjectWorktreeReclaim | undefined): string {
	if (entry?.status === "removing") {
		return t("settings.storage.worktrees.removing");
	}
	if (!entry?.scan) {
		return entry?.status === "error"
			? t("settings.storage.worktrees.unavailable")
			: t("settings.storage.worktrees.checking");
	}
	const count = removableWorktrees(entry.scan).length;
	const size = formatBytes(removableBytes(entry.scan));
	const removable =
		count === 0
			? t("settings.storage.worktrees.none")
			: count === 1
				? t("settings.storage.worktrees.removableFreeOne", { size })
				: t("settings.storage.worktrees.removableFreeMany", { count, size });
	const built = entry.storage ? buildOutputBytes(entry.storage) : 0;
	if (built === 0) return removable;
	return `${t("settings.storage.worktrees.buildOutput", { size: formatBytes(built) })} · ${removable}`;
}

function ProjectWorktrees({
	project,
	entry,
	autoRemove,
	autoRemoveLoaded,
	autoRemoveBusy,
	autoRemoveError,
}: {
	project: Project;
	entry: ProjectWorktreeReclaim | undefined;
	autoRemove: WorktreeAutoRemoveProjectState | undefined;
	autoRemoveLoaded: boolean;
	autoRemoveBusy: boolean;
	autoRemoveError: string | undefined;
}) {
	const switchId = useId();
	const [confirming, setConfirming] = useState<null | "clean" | "ignored">(
		null,
	);
	const scan = entry?.scan;
	const removable = scan ? removableWorktrees(scan) : [];
	const ignored = scan
		? ignoredFilesWorktrees(scan).filter((checkout) =>
				Boolean(checkout.ignoredFiles?.digest),
			)
		: [];
	const rows = scan ? storageRows(scan, entry?.storage) : [];
	const busy = entry?.status === "scanning" || entry?.status === "removing";
	const ready = entry?.status === "ready";
	const freed = scan ? formatBytes(removableBytes(scan)) : "";
	const ignoredFreed = formatBytes(
		ignored.reduce((total, checkout) => total + (checkout.sizeBytes ?? 0), 0),
	);
	const autoRemoveEnabled = autoRemove?.enabled ?? false;
	const showOffer =
		scan !== undefined &&
		autoRemove !== undefined &&
		!autoRemoveEnabled &&
		!autoRemove.offerDismissed &&
		shouldOfferWorktreeAutoRemove(scan);
	const lastRemoved = autoRemove?.lastRemoved;
	const activeConfirm =
		confirming === "clean" && removable.length > 0
			? "clean"
			: confirming === "ignored" && ignored.length > 0
				? "ignored"
				: null;
	const confirmQuestion =
		activeConfirm === "ignored"
			? ignored.length === 1
				? t("settings.storage.worktrees.confirmIgnoredOne", {
						size: ignoredFreed,
					})
				: t("settings.storage.worktrees.confirmIgnoredMany", {
						count: ignored.length,
						size: ignoredFreed,
					})
			: removable.length === 1
				? t("settings.storage.worktrees.confirmOne", { size: freed })
				: t("settings.storage.worktrees.confirmMany", {
						count: removable.length,
						size: freed,
					});
	return (
		<div className="flex flex-col gap-2">
			<div className="flex items-center gap-2">
				<div className="flex min-w-px flex-1 flex-col gap-1">
					<p className="truncate text-sm font-medium text-foreground">
						{project.name}
					</p>
					<p className="text-xs text-muted-foreground">{statusText(entry)}</p>
				</div>
				<RefreshButton
					busy={entry?.status === "scanning"}
					disabled={busy || activeConfirm !== null}
					onClick={() => {
						void inspectProjectStorage(project.path);
						void loadWorktreeAutoRemove([project.path]);
					}}
				/>
				{removable.length > 0 && activeConfirm === null ? (
					<Button
						variant="outline"
						className="h-8 shrink-0 rounded-md px-3 text-xs tabular-nums"
						disabled={!ready}
						onClick={() => setConfirming("clean")}
					>
						{t("settings.storage.worktrees.removeCount", {
							count: removable.length,
							size: freed,
						})}
					</Button>
				) : null}
				{ignored.length > 0 && activeConfirm === null ? (
					<Button
						variant="outline"
						className="h-8 shrink-0 rounded-md px-3 text-xs tabular-nums"
						disabled={!ready}
						onClick={() => setConfirming("ignored")}
					>
						{t("settings.storage.worktrees.removeIgnoredCount", {
							count: ignored.length,
							size: ignoredFreed,
						})}
					</Button>
				) : null}
			</div>
			{activeConfirm !== null && scan ? (
				<InlineConfirmRow
					question={confirmQuestion}
					wholeQuestion={activeConfirm === "ignored"}
					confirmLabel={t("settings.storage.worktrees.remove")}
					busy={!ready}
					onCancel={() => setConfirming(null)}
					onConfirm={() => {
						const mode = activeConfirm;
						setConfirming(null);
						void (
							mode === "ignored"
								? reclaimIgnoredProjectWorktrees
								: reclaimProjectWorktrees
						)(project.path);
					}}
				>
					{activeConfirm === "ignored" ? (
						<>
							<span>{confirmQuestion}</span>
							<ul className="mt-2 flex max-h-40 flex-col gap-1 overflow-y-auto border-t border-border/60 pt-2 font-normal">
								{ignored.map((checkout) => (
									<li
										key={checkout.instance.instanceToken}
										className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-0.5 text-xs"
									>
										<span className="font-medium text-foreground [overflow-wrap:anywhere]">
											{checkout.branch ??
												t("settings.storage.worktrees.detached")}
										</span>
										<span className="text-muted-foreground [overflow-wrap:anywhere]">
											{holdLabel("ignored_files", checkout.ignoredFiles)}
										</span>
									</li>
								))}
							</ul>
						</>
					) : (
						confirmQuestion
					)}
				</InlineConfirmRow>
			) : null}
			{showOffer ? (
				<div
					role="region"
					aria-label={t("settings.storage.worktrees.autoRemove.label")}
					className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-glass-tint px-3 py-2 text-xs"
				>
					<span className="min-w-0 flex-1 text-foreground [overflow-wrap:anywhere]">
						{removable.length === 1
							? t("settings.storage.worktrees.autoRemove.offerOne", {
									size: freed,
								})
							: t("settings.storage.worktrees.autoRemove.offerMany", {
									count: removable.length,
									size: freed,
								})}
					</span>
					<div className="flex shrink-0 items-center gap-2">
						<Button
							variant="ghost"
							className="h-7 rounded-md px-2.5 text-xs"
							disabled={autoRemoveBusy}
							onClick={() =>
								void dismissProjectWorktreeAutoRemoveOffer(project.path)
							}
						>
							{t("settings.storage.worktrees.autoRemove.notNow")}
						</Button>
						<Button
							variant="outline"
							className="h-7 rounded-md px-2.5 text-xs"
							disabled={autoRemoveBusy}
							onClick={() =>
								void setProjectWorktreeAutoRemove(project.path, true)
							}
						>
							{t("settings.storage.worktrees.autoRemove.turnOn")}
						</Button>
					</div>
				</div>
			) : null}
			<div className="flex items-start justify-between gap-3 py-1">
				<div className="flex min-w-0 flex-col gap-0.5">
					<label
						htmlFor={switchId}
						className="text-xs font-medium text-foreground"
					>
						{t("settings.storage.worktrees.autoRemove.label")}
					</label>
					<p
						id={`${switchId}-desc`}
						className="text-xs text-muted-foreground [overflow-wrap:anywhere]"
					>
						{t("settings.storage.worktrees.autoRemove.desc")}
					</p>
					{lastRemoved && lastRemoved.removedCount > 0 ? (
						<p className="text-xs tabular-nums text-muted-foreground">
							{lastRemoved.removedCount === 1
								? t("settings.storage.worktrees.autoRemove.lastRemovedOne", {
										size: formatBytes(lastRemoved.freedBytes),
										when: momentLabel(lastRemoved.removedAtMs, Date.now()),
									})
								: t("settings.storage.worktrees.autoRemove.lastRemovedMany", {
										count: lastRemoved.removedCount,
										size: formatBytes(lastRemoved.freedBytes),
										when: momentLabel(lastRemoved.removedAtMs, Date.now()),
									})}
						</p>
					) : null}
				</div>
				<Switch
					id={switchId}
					aria-describedby={`${switchId}-desc`}
					checked={autoRemoveEnabled}
					disabled={!autoRemoveLoaded || autoRemoveBusy}
					onCheckedChange={(checked) =>
						void setProjectWorktreeAutoRemove(project.path, checked)
					}
				/>
			</div>
			{autoRemoveError ? (
				<ErrorText className="text-xs">{autoRemoveError}</ErrorText>
			) : null}
			{entry?.status === "error" ? (
				<ErrorText className="text-xs">{entry.message}</ErrorText>
			) : null}
			{entry?.status === "ready" && entry.summary ? (
				<SummaryText summary={entry.summary} scan={entry.scan} />
			) : null}
			{rows.length > 0 ? <WorktreeList rows={rows} /> : null}
		</div>
	);
}

/** One disk's free space and a thin bar of how full it is, in the warning
 *  color only below the low-disk line. */
function VolumeLine({ volume, label }: { volume: VolumeSpace; label: string }) {
	const used =
		volume.totalBytes > 0 ? 1 - volume.freeBytes / volume.totalBytes : 0;
	return (
		<div className="flex max-w-80 flex-col gap-1">
			<p className="text-xs tabular-nums text-muted-foreground">{label}</p>
			<div
				role="meter"
				aria-label={label}
				aria-valuemin={0}
				aria-valuemax={100}
				aria-valuenow={Math.round(used * 100)}
				className="h-1 w-full overflow-hidden rounded-full bg-muted"
			>
				<div
					className={cn(
						"h-full rounded-full",
						isLowDiskSpace(volume)
							? "bg-status-warn"
							: "bg-muted-foreground/50",
					)}
					style={{ width: `${Math.min(100, Math.max(0, used * 100))}%` }}
				/>
			</div>
		</div>
	);
}

/** The free space of each disk the projects are on; with several disks,
 *  each names its projects. */
function FreeSpace({
	projects,
	state,
}: {
	projects: readonly Project[];
	state: Readonly<Record<string, ProjectWorktreeReclaim>>;
}) {
	const volumes = volumesOf(
		projects.flatMap((project) => {
			const storage = state[project.path]?.storage;
			return storage ? [{ project, storage }] : [];
		}),
	);
	return volumes.map(({ volume, projects: onVolume }) => {
		const values = {
			free: formatBytes(volume.freeBytes),
			total: formatBytes(volume.totalBytes),
		};
		const label =
			volumes.length === 1
				? t("settings.storage.worktrees.freeSpace", values)
				: t("settings.storage.worktrees.freeSpaceOn", {
						...values,
						projects: onVolume.map((project) => project.name).join(", "),
					});
		return <VolumeLine key={volume.id} volume={volume} label={label} />;
	});
}

/** Every registered local Git project, inspected when the page opens. */
export function ProjectStorageSection() {
	const local = useLocalRepositoryProjects();
	const state = useSyncExternalStore(
		subscribeWorktreeReclaim,
		getWorktreeReclaimState,
	);
	const paths = local.map((project) => project.path).join("\n");
	useEffect(() => {
		const list = paths ? paths.split("\n") : [];
		if (list.length === 0) return;
		void loadWorktreeAutoRemove(list);
		for (const path of list) {
			void inspectProjectStorage(path);
		}
	}, [paths]);
	if (local.length === 0) return null;
	return (
		<section className="flex w-full flex-col gap-6 border-t border-border py-8">
			<div className="flex flex-col gap-1.5">
				<p className="text-sm font-medium text-foreground">
					{t("settings.storage.worktrees.title")}
				</p>
				<p className="text-xs text-muted-foreground">
					{t("settings.storage.worktrees.desc")}
				</p>
				<FreeSpace projects={local} state={state.projects} />
			</div>
			{local.map((project) => (
				<ProjectWorktrees
					key={project.id}
					project={project}
					entry={state.projects[project.path]}
					autoRemove={state.autoRemove[project.path]}
					autoRemoveLoaded={Boolean(state.autoRemoveLoaded[project.path])}
					autoRemoveBusy={Boolean(state.autoRemoveBusy[project.path])}
					autoRemoveError={state.autoRemoveError[project.path]}
				/>
			))}
		</section>
	);
}
