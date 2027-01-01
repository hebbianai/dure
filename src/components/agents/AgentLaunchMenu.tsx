import { ChevronDown, ChevronLeft, ChevronRight, Plus, Shield } from "lucide-react";
import {
	Fragment,
	type ReactElement,
	type ReactNode,
	useCallback,
	useEffect,
	useId,
	useLayoutEffect,
	useRef,
	useState,
} from "react";
import { Button } from "@/components/ui/button";
import { useNowTick } from "@/components/spaces/useNowTick";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuSeparator,
	DropdownMenuSub,
	DropdownMenuSubContent,
	DropdownMenuSubTrigger,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
	besidePill,
	choiceDescription,
	type LaunchChoice,
	type LaunchField,
	type LaunchSurface,
	type LaunchUsage,
	launchFieldLabel,
	launchRows,
	launchUsage,
	submenuFits,
	workLabel,
} from "@/lib/agents/launchMenu";
import { t } from "@/lib/i18n";
import { MENU_SIDE_OFFSET, OPAQUE_SURFACE_CLASS } from "@/lib/ui/menuSurface";
import { cn } from "@/lib/utils";
import { kindRefusalLabels, type ProviderRefusalView } from "@/lib/work/providerRefusal";

interface LaunchRow {
	value: string;
	content: ReactNode;
	/** A second step inside this row, such as picking effort after adding a model. */
	onBack?(): void;
	beside?: string;
	note?: string;
	slot?(node: ReactElement): ReactNode;
	warning?: boolean;
	danger?: boolean;
	disabled?: boolean;
}

export interface AgentLaunchMenuProps {
	surface: LaunchSurface;
	open?: boolean;
	choice?: LaunchChoice;
	model: string;
	effort?: string;
	/** The refusal of the chosen kind, independent of a single account's usage. */
	workRefusal?: ProviderRefusalView;
	selectedUsage?: LaunchUsage;
	unavailableReason?: string;
	/** Keep a waiting trigger focusable so its explanation can be read. */
	waitingDescriptionId?: string;
	rows: Partial<Record<LaunchField, LaunchRow>>;
	disabled?: boolean;
	/** A Settings + opens the same model list directly. */
	addLabel?: string;
	footer?: ReactNode;
	onOpenChange?(open: boolean): void;
	onFieldOpen?(field: LaunchField): void;
	modelPickerRequest?: number;
}

const panel = cn(
	OPAQUE_SURFACE_CLASS,
	"w-80 max-w-[calc(100vw-1rem)] max-h-(--radix-dropdown-menu-content-available-height) overflow-y-auto",
);
const item = "min-h-8 whitespace-normal wrap-anywhere";
const edge = 8;

function LaunchPage({ field, row, back }: { field: LaunchField; row: LaunchRow; back?: () => void }) {
	const panel = useRef<HTMLDivElement>(null);
	const nested = !!row.onBack;
	const previous = useRef(false);
	useLayoutEffect(() => {
		if (nested === previous.current) return;
		previous.current = nested;
		// The previous selection unmounted. Keep keyboard navigation in the
		// menu, including when returning to search without saving an effort.
		panel.current?.querySelector<HTMLElement>('input, [role="menuitemradio"]:not([data-disabled])')?.focus();
	}, [nested]);
	const goBack = row.onBack ?? back;
	return (
		<div ref={panel}>
			{goBack && (
				<DropdownMenuItem
					data-back=""
					className={cn(item, "sticky -top-1 z-30 bg-glass-pane")}
					onSelect={(event) => {
						event.preventDefault();
						goBack();
					}}
				>
					<ChevronLeft aria-hidden="true" />
					{launchFieldLabel(field)}
				</DropdownMenuItem>
			)}
			{row.content}
		</div>
	);
}

/** A single controlled menu. Where a second panel cannot fit beside it,
 * replace its contents without moving the anchor or obscuring the pill. */
export function AgentLaunchMenu({
	surface,
	open: controlled,
	choice = null,
	model,
	effort,
	rows,
	workRefusal,
	selectedUsage,
	unavailableReason,
	waitingDescriptionId,
	disabled,
	addLabel,
	footer,
	onOpenChange,
	onFieldOpen,
	modelPickerRequest = 0,
}: AgentLaunchMenuProps) {
	const [expanded, setOpen] = useState(false);
	const open = controlled ?? expanded;
	const selectionId = useId();
	const [inline, setInline] = useState(true);
	const [placement, setPlacement] = useState({
		offset: 0, top: edge, bottom: edge,
	});
	const [active, setActive] = useState<LaunchField>();
	const menu = useRef<HTMLDivElement>(null);
	const returnTo = useRef<string>(undefined);
	const requested = useRef(modelPickerRequest);
	const fields = launchRows(surface, choice, rows);
	const beside = besidePill(fields, rows);
	const auto = t("settings.general.defaultProvider.auto");
	const lead = choice === "auto" ? auto : choice ? workLabel(choice) : undefined;
	const refusal = choice && choice !== "auto" ? workRefusal : undefined;
	const now = useNowTick(selectedUsage?.fullUntilMs !== undefined || !!refusal);
	const usage = selectedUsage && launchUsage(selectedUsage, now);
	const reason = refusal ? kindRefusalLabels(refusal, now).pill
		: !choice && usage?.until ? t("work.launch.noRoom") : undefined;
	const description = choiceDescription(choice);
	const current = active && fields.includes(active) && !rows[active]?.disabled ? active : undefined;
	const page = inline && current;
	const settings = surface === "settings";
	const blocked = disabled || !!waitingDescriptionId;

	const show = useCallback((next: boolean, field?: LaunchField) => {
		if (next && blocked) return;
		setOpen(next);
		setActive(next ? field : undefined);
		onOpenChange?.(next);
		if (next && field) onFieldOpen?.(field);
	}, [blocked, onOpenChange, onFieldOpen]);

	function enter(field: LaunchField) {
		setActive(field);
		onFieldOpen?.(field);
	}

	function back() {
		returnTo.current = current;
		setActive(undefined);
	}

	function stepBack(event: { preventDefault(): void }) {
		const goBack = current && (rows[current]?.onBack ?? (page && !addLabel ? back : undefined));
		if (!goBack) return;
		event.preventDefault();
		goBack();
	}

	useEffect(() => {
		if (!open || !blocked) return;
		show(false);
	}, [open, blocked, show]);

	useEffect(() => {
		if (modelPickerRequest === requested.current) return;
		requested.current = modelPickerRequest;
		if (rows.model) show(true, "model");
	}, [modelPickerRequest, rows.model, show]);

	useLayoutEffect(() => {
		if (!open || addLabel) return;
		const measure = () => {
			const rect = menu.current?.getBoundingClientRect();
			if (!rect?.width || (inline && active)) return;
			const next = !submenuFits(rect, window.innerWidth, MENU_SIDE_OFFSET + edge);
			if (next === inline) return;
			const focused = menu.current?.querySelector<HTMLElement>("[data-launch-row]:focus");
			returnTo.current = focused?.dataset.launchRow;
			setInline(next);
		};
		// Measure after the floating layer has chosen a side and aligned to
		// the trigger. A wide window can still leave no room on either side.
		const frame = requestAnimationFrame(measure);
		window.addEventListener("resize", measure);
		return () => {
			cancelAnimationFrame(frame);
			window.removeEventListener("resize", measure);
		};
	}, [open, addLabel, inline, active]);

	useLayoutEffect(() => {
		if (!open) return;
		const field = returnTo.current;
		if (!field && !page) return;
		const target = field
			? `[data-launch-row="${field}"]`
			: 'input, [role^="menuitem"]:not([data-disabled]):not([data-back])';
		menu.current?.querySelector<HTMLElement>(target)?.focus();
		returnTo.current = undefined;
	}, [open, inline, page]);

	// Keep the side panel on the same side of the pill as the main menu.
	// A long catalog can otherwise cover the composer as it fills the window.
	useLayoutEffect(() => {
		if (inline || !current) return;
		const root = menu.current;
		const trigger = root?.querySelector<HTMLElement>(`[data-launch-row="${current}"]`);
		if (!root || !trigger) return;
		const place = () => {
			const bounds = root.getBoundingClientRect();
			const above = root.dataset.side === "top";
			setPlacement({
				offset: bounds.top - trigger.getBoundingClientRect().top,
				top: above ? edge : Math.max(edge, bounds.top),
				bottom: above ? Math.max(edge, window.innerHeight - bounds.bottom) : edge,
			});
		};
		const frame = requestAnimationFrame(place);
		window.addEventListener("resize", place);
		return () => {
			cancelAnimationFrame(frame);
			window.removeEventListener("resize", place);
		};
	}, [current, inline]);

	function rowFor(field: LaunchField) {
		const row = rows[field];
		if (!row) return null;
		const label = launchFieldLabel(field);
		let value = row.value;
		if (field === "account" && usage) value = usage.label;
		if (field === "model" && refusal) {
			value = model ? `${model} · ${t("work.new.providerUnavailable")}` : t("work.launch.noModelAvailable");
		}
		const words = (
			<>
				<span className="shrink-0">{label}</span>
				<span className={cn("min-w-0 flex-1 text-right text-muted-foreground",
					(row.warning || (field === "account" && usage?.until)) && "text-status-warn", row.danger && "text-destructive")}>
					{value}
				</span>
			</>
		);
		const props = {
			"data-launch-row": field, disabled: row.disabled,
			title: [label === value ? label : `${label}: ${value}`, row.note].filter(Boolean).join(" · "),
			"aria-label": row.note ? `${label}: ${row.note}` : label,
			"aria-description": value,
			className: cn(item, "w-full"),
		};
		if (inline) return (
			<DropdownMenuItem
				{...props}
				aria-haspopup="menu"
				onSelect={(event) => {
					event.preventDefault();
					enter(field);
				}}
				onKeyDown={(event) => {
					if (event.key !== "ArrowRight" || row.disabled) return;
					event.preventDefault();
					enter(field);
				}}
			>
				{words}
				<ChevronRight aria-hidden="true" />
			</DropdownMenuItem>
		);
		return (
			<DropdownMenuSub
				open={current === field}
				onOpenChange={(next) => {
					if (next) enter(field);
					else setActive((old) => old === field ? undefined : old);
				}}
			>
				<DropdownMenuSubTrigger {...props}>{words}</DropdownMenuSubTrigger>
				<DropdownMenuSubContent
					className={panel}
					onFocus={(event) => {
						const content = event.currentTarget;
						// Start keyboard entry in search. Leaving an option with
						// the pointer can also focus the panel, so ignore moves within it.
						if (field !== "model" || event.target !== content || content.contains(event.relatedTarget)) return;
						const search = content.querySelector<HTMLInputElement>('input[type="search"]');
						if (!search) return;
						event.preventDefault();
						search.focus();
					}}
					onEscapeKeyDown={stepBack}
					onKeyDown={(event) => { if (event.key === "ArrowLeft") stepBack(event); }}
					alignOffset={placement.offset}
					collisionPadding={{ top: placement.top, bottom: placement.bottom, left: edge, right: edge }}
				>
					<LaunchPage field={field} row={row} />
				</DropdownMenuSubContent>
			</DropdownMenuSub>
		);
	}

	const trigger = addLabel ? <Plus aria-hidden="true" className="size-3.5" /> : (
		<>
			{lead && <span>{lead}</span>}
			{(!reason || !lead) && (
				<span className={cn("min-w-0", settings ? "truncate" : "wrap-anywhere", (lead || unavailableReason) && "text-muted-foreground", rows.model?.warning && "text-status-warn")}>
					{model}
					{!reason && choice !== "auto" && effort && !rows.effort?.beside && (
						<> <span className="text-muted-foreground">{effort}</span></>
					)}
				</span>
			)}
			{reason && <>
				{(lead || model) && <span className="text-muted-foreground">·</span>}
				<span className="text-status-warn">{reason}</span>
			</>}
			<ChevronDown aria-hidden="true" className="size-3 text-muted-foreground" />
		</>
	);
	return (
		<div className={cn("flex min-w-0 max-w-full items-center gap-x-2 gap-y-1", !settings && "flex-wrap justify-end", addLabel && "shrink-0")}>
			{beside.length > 0 && (
				<div className="flex min-w-0 flex-wrap items-center gap-x-1 text-muted-foreground">
					{beside.map(({ field, label }, index) => (
						<Fragment key={field}>
							{index > 0 && <span aria-hidden="true">·</span>}
							<Button
								type="button"
								size="xs"
								variant="ghost"
								wrap
								className={cn("px-0.5 font-normal", rows[field]?.danger && "text-destructive")}
								disabled={disabled || rows[field]?.disabled}
								onClick={() => show(true, field)}
							>
								{field === "permissions" && <Shield aria-hidden="true" className="size-3" />}
								{label}
							</Button>
						</Fragment>
					))}
				</div>
			)}
			<DropdownMenu open={open} onOpenChange={(next) => show(next, addLabel ? "model" : undefined)}>
				<DropdownMenuTrigger asChild>
					<Button
						type="button"
						size={addLabel ? "icon-sm" : "sm"}
						variant="ghost"
						wrap={!settings}
						disabled={disabled}
						aria-disabled={waitingDescriptionId ? true : undefined}
						title={disabled ? undefined : rows.model?.note ?? rows.effort?.note}
						aria-label={addLabel ?? (settings ? undefined : t("work.new.runSettings"))}
						aria-describedby={waitingDescriptionId ?? (unavailableReason || !settings ? selectionId : undefined)}
						className={cn(
							"rounded-full bg-glass-tint-hover font-normal hover:bg-glass-tint-selected aria-expanded:bg-glass-tint-selected",
							!settings && "min-h-8 px-3",
							settings && "max-w-full",
							addLabel && "shrink-0 text-muted-foreground",
						)}
					>
						<span className="contents" id={settings ? undefined : selectionId}>{trigger}{rows.model?.note && <span className="sr-only"> {rows.model.note}</span>}</span>
					</Button>
				</DropdownMenuTrigger>
				{settings && unavailableReason && <span id={selectionId} className="sr-only">{unavailableReason}</span>}
				<DropdownMenuContent
					ref={menu}
					align={settings ? "start" : "end"}
					className={cn(panel, settings && "max-w-screen")}
					collisionPadding={settings ? { top: edge, bottom: edge } : edge}
					onEscapeKeyDown={stepBack}
					onKeyDown={(event) => { if (event.key === "ArrowLeft" && !event.defaultPrevented) stepBack(event); }}
				>
					{page ? (
						<LaunchPage field={page} row={rows[page]!} back={addLabel ? undefined : back} />
					) : (
						<>
							{unavailableReason && <p className="px-2 py-2 text-xs text-muted-foreground wrap-anywhere">{unavailableReason}</p>}
							{description && (
								<>
									<p className="px-2 py-2 text-xs leading-5">{description}</p>
									<DropdownMenuSeparator />
								</>
							)}
							{fields.map((field, index) => (
								<Fragment key={field}>
									{index > 0 && (field === "account" || (field === "computer" && !fields.includes("account"))) && <DropdownMenuSeparator />}
									{rows[field]?.slot ? rows[field].slot(rowFor(field)!) : rowFor(field)}
								</Fragment>
							))}
							{footer}
						</>
					)}
				</DropdownMenuContent>
			</DropdownMenu>
		</div>
	);
}
