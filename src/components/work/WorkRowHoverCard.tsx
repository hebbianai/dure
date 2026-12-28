import { Cloud, Folder, GitBranch, Laptop, Server, UserRound } from "lucide-react";
import { HoverCard as HoverCardPrimitive } from "radix-ui";
import {
	type PointerEvent,
	type ReactElement,
	useCallback,
	useEffect,
	useRef,
	useState,
} from "react";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import type { WorkRow } from "@/components/work/useWorkConversations";
import { useWorkRowHoverInfo } from "@/components/work/useWorkRowHoverInfo";
import {
	FLOATING_DARK_EDGE_CLASS,
	MENU_SURFACE_CLASS,
} from "@/lib/ui/menuSurface";
import { watchTooltipDismissal } from "@/lib/ui/tooltipDismissal";
import { cn } from "@/lib/utils";
import {
	canShowWorkRowHoverCard,
	type WorkRowHoverEnvironmentKind,
} from "@/lib/work/workRowHoverInfo";

/** Deliberate hover delay so sweeping the pointer across the Work list never
 * flickers cards open. */
export const WORK_ROW_HOVER_DELAY_MS = 400;

/** Side gap between the Work list row and its floating summary card. */
const HOVER_CARD_SIDE_OFFSET = 8;

/** Read-only floating summary card for a Work conversation list row.
 *
 * - Idle rows hold no store subscriptions: metadata is read only while the
 *   single hovered row's card is mounted.
 * - `pointer-events-none` plus instant close on pointer leave ensures moving
 *   from the Work list into the conversation pane never traps the cursor.
 * - Dismisses immediately on click, right-click menu, drag, scroll, Escape, or
 *   window blur. */
export function WorkRowHoverCard({
	row,
	name,
	unreachable,
	children,
}: {
	row: WorkRow;
	name: string;
	unreachable?: string;
	children: ReactElement;
}) {
	const eligible = canShowWorkRowHoverCard(row, name);
	const [open, setOpen] = useState(false);
	const [trigger, setTrigger] = useState<HTMLElement | null>(null);
	const openRef = useRef(false);
	const timerRef = useRef<number | null>(null);
	const stopWatchingRef = useRef<(() => void) | null>(null);

	const clearTimer = useCallback(() => {
		if (timerRef.current !== null) {
			window.clearTimeout(timerRef.current);
			timerRef.current = null;
		}
	}, []);

	const retire = useCallback(() => {
		clearTimer();
		stopWatchingRef.current?.();
		stopWatchingRef.current = null;
	}, [clearTimer]);

	const dismiss = useCallback(() => {
		retire();
		if (!openRef.current) return;
		openRef.current = false;
		setOpen(false);
	}, [retire]);

	// Reset whenever eligibility drops, the row identity changes, or unmount.
	useEffect(() => {
		void row.key;
		if (!eligible) dismiss();
		return dismiss;
	}, [eligible, row.key, dismiss]);

	const onPointerMove = useCallback(
		(event: PointerEvent<HTMLElement>) => {
			if (!eligible || event.pointerType === "touch") return;
			const target = event.target as Element | null;
			const current = event.currentTarget;
			// Do not open while dragging, hovering a nested button with its own
			// tooltip (e.g. Resume), or while this row's context menu is open.
			if (
				event.buttons > 0 ||
				target?.closest("[data-tooltip-trigger]") ||
				current.closest("[data-state='open']")
			) {
				dismiss();
				return;
			}
			if (openRef.current || timerRef.current !== null) return;
			stopWatchingRef.current ??= watchTooltipDismissal(current, dismiss);
			timerRef.current = window.setTimeout(() => {
				timerRef.current = null;
				if (!current.isConnected || current.closest("[data-state='open']")) {
					dismiss();
					return;
				}
				openRef.current = true;
				setOpen(true);
			}, WORK_ROW_HOVER_DELAY_MS);
		},
		[eligible, dismiss],
	);

	if (!eligible) return children;

	return (
		<HoverCardPrimitive.Root
			open={open}
			openDelay={WORK_ROW_HOVER_DELAY_MS}
			closeDelay={0}
			onOpenChange={(next) => {
				if (!next) dismiss();
			}}
		>
			<HoverCardPrimitive.Trigger
				asChild
				ref={setTrigger}
				onPointerMove={onPointerMove}
				onPointerLeave={dismiss}
				onContextMenu={dismiss}
				onDragStart={dismiss}
			>
				{children}
			</HoverCardPrimitive.Trigger>
			{open && (
				<HoverCardPrimitive.Portal container={trigger?.ownerDocument.body}>
					<HoverCardPrimitive.Content
						data-slot="work-row-hover-card"
						aria-hidden="true"
						side="right"
						align="start"
						sideOffset={HOVER_CARD_SIDE_OFFSET}
						collisionPadding={12}
						className={cn(
							MENU_SURFACE_CLASS,
							FLOATING_DARK_EDGE_CLASS,
							"pointer-events-none z-[100] w-68 max-w-80 p-3 text-popover-foreground duration-100 animate-in fade-in-0 zoom-in-95 data-[side=left]:slide-in-from-right-1 data-[side=right]:slide-in-from-left-1 motion-reduce:animate-none",
						)}
					>
						<WorkRowHoverCardBody row={row} name={name} unreachable={unreachable} />
					</HoverCardPrimitive.Content>
				</HoverCardPrimitive.Portal>
			)}
		</HoverCardPrimitive.Root>
	);
}

function EnvironmentIcon({ kind }: { kind: WorkRowHoverEnvironmentKind }) {
	const className = "size-3.5 shrink-0 text-muted-foreground";
	if (kind === "cloud") return <Cloud aria-hidden="true" className={className} />;
	if (kind === "server") return <Server aria-hidden="true" className={className} />;
	return <Laptop aria-hidden="true" className={className} />;
}

/** Mounted only while the card is open so idle list rows pay zero selector cost. */
function WorkRowHoverCardBody({ row, name, unreachable }: { row: WorkRow; name: string; unreachable?: string }) {
	const info = useWorkRowHoverInfo(row, name);

	const hasDetails = Boolean(
		info.repository ||
			info.branch ||
			info.environment ||
			info.provider ||
			info.account,
	);

	return (
		<div className="flex flex-col gap-2.5 text-xs">
			<div
				data-slot="work-row-hover-title"
				className="leading-4 font-medium break-words text-foreground"
			>
				{info.title}
			</div>
			{unreachable && <div className="text-muted-foreground [overflow-wrap:anywhere]">{unreachable}</div>}
			{hasDetails && (
				<div className="flex flex-col gap-2 text-muted-foreground">
					{(info.repository || info.branch) && (
						<div className="flex items-start gap-2">
							{info.branch ? (
								<GitBranch
									aria-hidden="true"
									className="mt-0.5 size-3.5 shrink-0 text-muted-foreground"
								/>
							) : (
								<Folder
									aria-hidden="true"
									className="mt-0.5 size-3.5 shrink-0 text-muted-foreground"
								/>
							)}
							<div className="flex min-w-0 flex-1 flex-col gap-0.5">
								{info.repository && (
									<span
										data-slot="work-row-hover-repo"
										className="truncate text-foreground/90"
									>
										{info.repository}
									</span>
								)}
								{info.branch && (
									<span
										data-slot="work-row-hover-branch"
										className="font-mono text-meta leading-4 break-all text-muted-foreground"
									>
										{info.branch}
									</span>
								)}
							</div>
						</div>
					)}
					{info.environment && (
						<div
							data-slot="work-row-hover-env"
							className="flex items-center gap-2"
						>
							<EnvironmentIcon kind={info.environment.kind} />
							<span className="truncate text-foreground/90">
								{info.environment.label}
							</span>
						</div>
					)}
					{info.provider && (
						<div
							data-slot="work-row-hover-provider"
							className="flex items-center gap-2"
						>
							<ProviderGlyph
								provider={info.provider.id}
								className="size-3.5 shrink-0 text-muted-foreground"
							/>
							<span className="truncate text-muted-foreground">
								{info.provider.label}
								{info.provider.model && (
									<span className="text-muted-foreground/80">
										{" · "}
										{info.provider.model}
									</span>
								)}
							</span>
						</div>
					)}
					{info.account && (
						<div
							data-slot="work-row-hover-account"
							className="flex items-start gap-2"
						>
							<UserRound
								aria-hidden="true"
								className="mt-0.5 size-3.5 shrink-0 text-muted-foreground"
							/>
							<span className="min-w-0 break-words text-muted-foreground">
								{info.account}
							</span>
						</div>
					)}
				</div>
			)}
		</div>
	);
}
