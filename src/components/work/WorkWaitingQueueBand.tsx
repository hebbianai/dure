import { ArrowUp, Clock, Play, TriangleAlert, X } from "lucide-react";
import { useState } from "react";
import { sidebarSectionLabelTone } from "@/components/sidebar/SidebarItems";
import { Button } from "@/components/ui/button";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { WholeWords } from "@/components/ui/whole-words";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import {
	canStartQueuedItemNow,
	formatQueueWaitReason,
	queueRecoveryKind,
	type QueuedWorkEntry,
} from "@/lib/work/workStartQueue";
import {
	removeQueuedWorkItemWithUndo,
	reorderQueuedWorkItem,
	selectQueuedWorkItem,
	startQueuedWorkItemNow,
} from "@/lib/work/workStartQueueActions";

export interface WorkWaitingQueueBandProps {
	readonly entries: readonly QueuedWorkEntry[];
	readonly selectedKey: string | null;
	readonly collapsed: boolean;
	readonly nowMs: number;
	readonly lang: string;
	readonly serverNameOf?: (entry: QueuedWorkEntry) => string | null;
	readonly onToggleCollapsed: () => void;
	readonly onSelect?: (key: string) => void;
	readonly onStartNow?: (entry: QueuedWorkEntry) => Promise<boolean>;
	readonly onMoveUp?: (entry: QueuedWorkEntry) => Promise<boolean>;
	readonly onRemove?: (entry: QueuedWorkEntry) => Promise<boolean>;
}

function needsActionMark(entry: QueuedWorkEntry): boolean {
	const reason = entry.item.waitReason;
	if (!reason) return false;
	return (
		queueRecoveryKind(reason) !== null ||
		reason.kind === "sign_in_required" ||
		reason.kind === "folder_unavailable" ||
		reason.kind === "start_blocked"
	);
}

/** Collapsible "Waiting in line · N" band in the Work sidebar (#4858).
 * Reason lines never truncate or clamp; row buttons appear only on hover,
 * focus, or selection in the top-right title slot. */
export function WorkWaitingQueueBand({
	entries,
	selectedKey,
	collapsed,
	nowMs,
	lang,
	serverNameOf,
	onToggleCollapsed,
	onSelect = selectQueuedWorkItem,
	onStartNow = startQueuedWorkItemNow,
	onMoveUp = (entry) => reorderQueuedWorkItem(entry, "up"),
	onRemove = removeQueuedWorkItemWithUndo,
}: WorkWaitingQueueBandProps) {
	const [busyKeys, setBusyKeys] = useState<ReadonlySet<string>>(
		() => new Set(),
	);

	if (entries.length === 0) return null;

	const runRowAction = async (
		key: string,
		action: () => Promise<boolean>,
	) => {
		setBusyKeys((current) => {
			const next = new Set(current);
			next.add(key);
			return next;
		});
		try {
			await action();
		} finally {
			setBusyKeys((current) => {
				if (!current.has(key)) return current;
				const next = new Set(current);
				next.delete(key);
				return next;
			});
		}
	};

	return (
		<div
			data-slot="work-waiting-queue-band"
			className="mb-1.5"
		>
			<div className="group/label flex items-center gap-1 px-2.5 pb-0.5">
				<button
					type="button"
					aria-expanded={!collapsed}
					onClick={onToggleCollapsed}
					className={cn(
						"flex h-6 min-w-0 flex-1 items-center gap-1 rounded-md px-1 text-left text-[11px] font-medium outline-none focus-visible:ring-1 focus-visible:ring-ring",
						sidebarSectionLabelTone(),
					)}
				>
					<span className="truncate">{t("work.queue.bandTitle")}</span>
					<span className="shrink-0 font-normal text-muted-foreground/70 tabular-nums">
						· {entries.length}
					</span>
					<DisclosureChevron
						hint
						open={!collapsed}
						className="text-muted-foreground/70"
					/>
				</button>
			</div>
			{!collapsed && (
				<ul className="flex flex-col gap-px px-1.5">
					{entries.map((entry) => {
						const { item } = entry;
						const selected = entry.key === selectedKey;
						const busy = busyKeys.has(entry.key);
						const canStartNow = canStartQueuedItemNow(item);
						const canMoveUp = item.position > 1;
						const actionNeeded = needsActionMark(entry);
						const reasonText = formatQueueWaitReason(
							item.waitReason,
							nowMs,
							lang,
							{
								serverName: serverNameOf?.(entry) ?? null,
								providerId: item.providerId,
							},
						);
						return (
							<li key={entry.key}>
								<div
									data-slot="work-queue-row"
									data-selected={selected || undefined}
									className="group/queue-row relative"
								>
									<button
										type="button"
										aria-current={selected || undefined}
										onClick={() => onSelect(entry.key)}
										className={cn(
											"flex w-full min-w-0 items-start gap-2 rounded-md py-1.5 pr-2 pl-2 text-left transition-colors duration-150 outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring",
											selected
												? "bg-glass-tint-selected text-foreground"
												: "group-hover/queue-row:bg-glass-tint-hover",
										)}
									>
										<span className="flex h-4 shrink-0 items-center">
											{actionNeeded ? (
												<TriangleAlert
													aria-hidden="true"
													className="size-3.5 text-status-warn"
												/>
											) : (
												<Clock
													aria-hidden="true"
													className="size-3.5 text-muted-foreground"
												/>
											)}
										</span>
										<span className="flex min-w-0 flex-1 flex-col gap-0.5">
											<span
												className={cn(
													"flex min-w-0 items-center gap-1.5",
													canMoveUp
														? selected
															? "pr-[68px]"
															: "group-hover/queue-row:pr-[68px] group-focus-within/queue-row:pr-[68px]"
														: selected
															? "pr-12"
															: "group-hover/queue-row:pr-12 group-focus-within/queue-row:pr-12",
												)}
											>
												<span className="shrink-0 text-meta text-muted-foreground tabular-nums">
													#{item.position}
												</span>
												<span
													data-slot="work-queue-row-title"
													className={cn(
														"min-w-0 flex-1 truncate text-xs",
														selected
															? "font-medium text-foreground"
															: "text-foreground/90",
													)}
												>
													{item.title}
												</span>
											</span>
											<span
												data-slot="work-queue-row-reason"
												className="min-w-0 text-meta text-muted-foreground break-words [overflow-wrap:anywhere]"
											>
												<WholeWords text={reasonText} />
											</span>
										</span>
									</button>
									<div
										data-slot="work-queue-row-actions"
										className={cn(
											"absolute top-1 right-1 flex items-center gap-0.5 transition-opacity",
											selected
												? "pointer-events-auto opacity-100"
												: "pointer-events-none opacity-0 group-focus-within/queue-row:pointer-events-auto group-focus-within/queue-row:opacity-100 group-hover/queue-row:pointer-events-auto group-hover/queue-row:opacity-100",
										)}
									>
										<Button
											type="button"
											variant="ghost"
											size="icon-xs"
											title={t("work.queue.action.startNow")}
											aria-label={t("work.queue.action.startNow")}
											disabled={busy || !canStartNow}
											className="size-[22px] text-muted-foreground hover:text-foreground"
											onClick={(event) => {
												event.stopPropagation();
												void runRowAction(entry.key, () => onStartNow(entry));
											}}
										>
											<Play className="size-3 fill-current" />
										</Button>
										{canMoveUp && (
											<Button
												type="button"
												variant="ghost"
												size="icon-xs"
												title={t("work.queue.action.moveUp")}
												aria-label={t("work.queue.action.moveUp")}
												disabled={busy}
												className="size-[22px] text-muted-foreground hover:text-foreground"
												onClick={(event) => {
													event.stopPropagation();
													void runRowAction(entry.key, () => onMoveUp(entry));
												}}
											>
												<ArrowUp className="size-3" />
											</Button>
										)}
										<Button
											type="button"
											variant="ghost"
											size="icon-xs"
											title={t("work.queue.action.takeOut")}
											aria-label={t("work.queue.action.takeOut")}
											disabled={busy}
											className="size-[22px] text-muted-foreground hover:text-foreground"
											onClick={(event) => {
												event.stopPropagation();
												void runRowAction(entry.key, () => onRemove(entry));
											}}
										>
											<X className="size-3" />
										</Button>
									</div>
								</div>
							</li>
						);
					})}
				</ul>
			)}
		</div>
	);
}
