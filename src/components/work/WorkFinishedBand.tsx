import type { ReactNode } from "react";
import { useMemo, useState } from "react";
import { DialogActionFooter } from "@/components/common/DialogActionFooter";
import { sidebarSectionLabelTone } from "@/components/sidebar/SidebarItems";
import { Button } from "@/components/ui/button";
import {
	Dialog,
	DialogContent,
	DialogDescription,
	DialogHeader,
	DialogTitle,
} from "@/components/ui/dialog";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { DureLoader } from "@/components/ui/dure-loader";
import { InsetPanel } from "@/components/ui/inset-panel";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { removeAgentWithResources } from "@/lib/agents/resourceLifecycle";
import { t } from "@/lib/i18n";
import { showErrorToast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import { changeWorkRow } from "@/lib/work/workListActions";
import {
	cleanupFinishedAgents,
	removableFinishedAgentIds,
} from "@/lib/work/finishedAgents";

const MAX_PREVIEW_NAMES = 8;

/** Collapsible Finished band at the bottom of the Work sidebar (folded by
 * default) with a one-click bulk cleanup action that preserves workspaces,
 * git worktrees, and conversation history. */
export function WorkFinishedBand({
	rows,
	renderRow,
	rowNameOf,
	stillFinished,
	removeAgent = removeAgentWithResources,
}: {
	readonly rows: readonly WorkRow[];
	readonly renderRow: (row: WorkRow) => ReactNode;
	readonly rowNameOf: (row: WorkRow) => string;
	readonly stillFinished: (row: WorkRow) => boolean | Promise<boolean>;
	readonly removeAgent?: (agentId: string) => Promise<void>;
}) {
	const [open, setOpen] = useState(false);
	const [confirmOpen, setConfirmOpen] = useState(false);
	const [cleaning, setCleaning] = useState(false);
	const [progress, setProgress] = useState<{
		readonly done: number;
		readonly total: number;
	} | null>(null);

	// A quiet agent that still runs only folds: a command may run under it that
	// its provider reported as done, and removing the agent would stop it.
	const cleanable = useMemo(
		() => rows.filter((row) => !row.agent || row.agent.session === "ended"),
		[rows],
	);
	const removableIds = useMemo(() => removableFinishedAgentIds(cleanable), [cleanable]);
	if (rows.length === 0) return null;

	const visibleRows = cleanable.slice(0, MAX_PREVIEW_NAMES);
	const overflowCount = Math.max(0, cleanable.length - MAX_PREVIEW_NAMES);

	const handleConfirmCleanup = async () => {
		if (cleaning) return;
		const byKey = new Map(cleanable.map((row) => [row.key, row]));
		const targets = [...byKey.keys()];
		const remaining = new Set(removableIds);
		let hideFailed = false;
		setCleaning(true);
		setProgress({ done: 0, total: targets.length });
		try {
			const result = await cleanupFinishedAgents(
				targets,
				async (key) => {
					const row = byKey.get(key)!;
					if (row.agent && remaining.delete(row.agent.id)) await removeAgent(row.agent.id);
					// Removal preserves history. Hide only this message, so a
					// later one makes the conversation visible again.
					if (row.direct) {
						try {
							await changeWorkRow(row, { operation: "hide" });
						} catch {
							hideFailed = true;
						}
					}
				},
				(done, total) => setProgress({ done, total }),
				(key) => stillFinished(byKey.get(key)!),
			);
			if (hideFailed) showErrorToast(t("work.row.saveFailed"));
			if (result.failed.length > 0) {
				showErrorToast(
					t("work.list.finished.cleanUpPartialFailed", {
						failed: result.failed.length,
						total: targets.length,
					}),
				);
			}
			setConfirmOpen(false);
		} finally {
			setCleaning(false);
			setProgress(null);
		}
	};

	return (
		<div
			data-slot="work-finished-band"
			className="mt-2 first:mt-0"
		>
			<div className="flex items-center gap-1 px-2.5 pb-0.5">
				<button
					type="button"
					aria-expanded={open}
					onClick={() => setOpen((current) => !current)}
					className={cn(
						"flex h-6 min-w-0 flex-1 items-center gap-1 rounded-md px-1 text-left text-[11px] font-medium outline-none focus-visible:ring-1 focus-visible:ring-ring",
						sidebarSectionLabelTone(),
					)}
				>
					<span className="truncate">{t("work.list.finished.label")}</span>
					<DisclosureChevron
						hint
						open={open}
						className="text-muted-foreground/70"
					/>
					<span className="pl-1 font-normal text-muted-foreground/70 tabular-nums">
						{rows.length}
					</span>
				</button>
				{(cleanable.length > 0 || cleaning) && (
					<Button
						type="button"
						variant="ghost"
						size="xs"
						aria-label={t("work.list.finished.cleanUpLabel")}
						disabled={cleaning}
						onClick={() => setConfirmOpen(true)}
						className="h-5 shrink-0 px-1.5 text-[11px] font-normal text-muted-foreground hover:text-foreground"
					>
						{t("work.list.finished.cleanUp")}
					</Button>
				)}
			</div>
			{open && (
				<ul className="flex flex-col gap-px px-1.5">
					{rows.map((row) => renderRow(row))}
				</ul>
			)}
			<Dialog
				open={confirmOpen}
				onOpenChange={(next) => {
					if (!cleaning) setConfirmOpen(next);
				}}
			>
				<DialogContent className="sm:max-w-md">
					<DialogHeader>
						<DialogTitle>{t("work.list.finished.confirmTitle")}</DialogTitle>
						<DialogDescription>
							{removableIds.length !== cleanable.length
								? t("work.list.finished.confirmWithHistory", { count: cleanable.length })
								: cleanable.length === 1
								? t("work.list.finished.confirmDescriptionOne")
								: t("work.list.finished.confirmDescription", {
										count: cleanable.length,
									})}
						</DialogDescription>
					</DialogHeader>
					<InsetPanel className="max-h-48 overflow-y-auto px-3 py-2">
						<ul className="m-0 flex list-none flex-col gap-1 p-0 text-xs text-foreground">
							{visibleRows.map((row) => (
								<li
									key={row.key}
									className="truncate"
								>
									{rowNameOf(row) || row.agent?.id || row.key}
								</li>
							))}
							{overflowCount > 0 && (
								<li className="text-meta text-muted-foreground">
									{t("work.recoveryRisk.more", { count: overflowCount })}
								</li>
							)}
						</ul>
					</InsetPanel>
					{cleaning && progress && (
						<div className="flex items-center gap-2 text-xs text-muted-foreground">
							<DureLoader size={14} decorative />
							<span>
								{t("work.list.finished.cleaning", {
									done: progress.done,
									total: progress.total,
								})}
							</span>
						</div>
					)}
					<DialogActionFooter
						onCancel={() => setConfirmOpen(false)}
						confirmLabel={t("work.list.finished.confirmAction")}
						busyLabel={
							progress
								? t("work.list.finished.cleaning", {
										done: progress.done,
										total: progress.total,
									})
								: undefined
						}
						busy={cleaning}
						variant="destructive"
						onConfirm={() => void handleConfirmCleanup()}
					/>
				</DialogContent>
			</Dialog>
		</div>
	);
}
