import { Check, Search } from "lucide-react";
import { type ReactNode, useId, useRef, useState } from "react";
import {
	DropdownMenuItem,
	DropdownMenuLabel,
	DropdownMenuSeparator,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { useNowTick } from "@/components/spaces/useNowTick";
import {
	choiceDescription,
	filterModels,
	launchGroupKey,
	type LaunchModelGroup,
	launchUsage,
	modelEntry,
	type WorkLevel,
	workLabel,
	workLevels,
} from "@/lib/agents/launchMenu";
import { effortLabel } from "@/lib/agents/providerModels";
import { t } from "@/lib/i18n";
import { composingKey } from "@/lib/ui/imeComposition";
import { cn } from "@/lib/utils";
import { kindRefusalLabels, type ProviderRefusalView } from "@/lib/work/providerRefusal";

interface PickEffect {
	value?: string;
	restarts?: boolean;
	restartsBecause?: string;
	unavailableReason?: string;
}

interface Option extends PickEffect {
	label: string;
	detail?: string;
	description?: string;
	hint?: string;
	warning?: boolean;
	disabled?: boolean;
	danger?: boolean;
	checked: boolean;
	onSelect(event: Event): void;
}

export function LaunchOption({ value, restarts, restartsBecause, danger, label, detail, description, hint, warning, disabled, unavailableReason, checked, onSelect }: Option) {
	const id = useId();
	return (
		<DropdownMenuItem
			role="menuitemradio"
			data-value={value}
			title={unavailableReason ?? restartsBecause}
			aria-label={description ? label : undefined}
			aria-checked={checked}
			aria-describedby={description ? id : undefined}
			textValue={label}
			className={cn("group/option min-h-8 scroll-mt-28 whitespace-normal wrap-anywhere", danger && "text-destructive")}
			disabled={disabled || !!unavailableReason}
			onSelect={onSelect}
		>
			<span className="min-w-0 flex-1">
				<span className="flex items-baseline justify-between gap-2">
					<span>
						{label}
						{detail && <span className="text-muted-foreground"> {detail}</span>}
					</span>
					{restarts && !unavailableReason && <span className="text-muted-foreground">{t("agents.runtime.optionRestarts")}</span>}
					{hint && (
						<span className={cn("text-right text-muted-foreground", warning && "text-status-warn")}>
							{hint}
						</span>
					)}
				</span>
				{description && (
					<span id={id} className="sr-only whitespace-normal text-meta text-muted-foreground group-focus/option:not-sr-only group-hover/option:not-sr-only">
						{description}
					</span>
				)}
				{unavailableReason && <span className="block text-meta">{unavailableReason}</span>}
			</span>
			<span className="size-3 shrink-0">{checked && <Check aria-hidden="true" />}</span>
		</DropdownMenuItem>
	);
}

export function LaunchPermissionOptions<Value extends string>({ options, value, onSelect }: {
	options: readonly { value: Value; label: string; description?: string; unavailableReason?: string; tone?: "danger" }[];
	value: Value | null;
	onSelect(value: Value): void;
}) {
	return options.map((option) => (
		<LaunchOption
			key={option.value}
			value={option.value}
			danger={option.tone === "danger" || option.value === "skip_permissions" || option.value === "bypass_approvals"}
			label={option.label}
			checked={value === option.value}
			unavailableReason={option.unavailableReason}
			description={option.value === "skip_permissions" || option.value === "bypass_approvals"
				? t("agents.permission.bypassHint")
				: option.description}
			onSelect={() => onSelect(option.value)}
		/>
	));
}

export function LaunchWorkOptions({ level, previews, onSelect }: {
	level: WorkLevel | null;
	previews: Record<WorkLevel, { label: string } | { refusal: ProviderRefusalView }>;
	onSelect(level: WorkLevel | null): void;
}) {
	const now = useNowTick(workLevels.some((level) => "refusal" in previews[level]));
	return (
		<>
			{workLevels.map((value) => {
				const entry = previews[value];
				return (
					<LaunchOption
						key={value}
						label={workLabel(value)}
						description={choiceDescription(value)}
						hint={"refusal" in entry ? kindRefusalLabels(entry.refusal, now).preview : entry.label}
						warning={"refusal" in entry}
						checked={value === level}
						onSelect={() => onSelect(value)}
					/>
				);
			})}
			<DropdownMenuSeparator />
			<LaunchOption
				label={workLabel(null)}
				hint={t("work.launch.chooseModel")}
				checked={level === null}
				onSelect={() => onSelect(null)}
			/>
		</>
	);
}

export function LaunchEffortOptions({ value, options, auto, onSelect }: {
	value: string | null | undefined;
	options: readonly { value: string; label: string; unavailableReason?: string }[];
	auto?: PickEffect & { current?: string };
	onSelect(value: string | null): void;
}) {
	return (
		<>
			{auto && (
				<>
					<LaunchOption
						label={t("settings.general.defaultProvider.auto")}
						value=""
						restarts={auto.restarts}
						hint={auto.current ? t("work.launch.effortNow", { effort: effortLabel(auto.current) }) : undefined}
						checked={value === null}
						unavailableReason={auto.unavailableReason}
						onSelect={() => onSelect(null)}
					/>
					<DropdownMenuSeparator />
				</>
			)}
			{options.map((option) => (
				<LaunchOption
					key={option.value}
					value={option.value}
					label={option.label}
					checked={value === option.value}
					unavailableReason={option.unavailableReason}
					onSelect={() => onSelect(option.value)}
				/>
			))}
		</>
	);
}

const modelAction = '[role^="menuitem"]:not([data-disabled]):not([data-back])';
const groupHeading = "sticky top-[calc(var(--back-height,0rem)+2.25rem)] z-10 flex flex-col gap-0.5 border-t border-border bg-glass-pane py-2 font-normal wrap-anywhere";

export function LaunchModelList({ groups, selected, auto, canUseTypedModel, fallback, onSelect }: {
	groups: readonly LaunchModelGroup[];
	fallback?(query: string): ReactNode;
	canUseTypedModel?(providerId: string, model: string): boolean;
	selected?: { providerId: string; model: string } | null;
	auto?: PickEffect & { hint?: string; disabled?: boolean; onSelect(): void };
	onSelect(providerId: string, model: string, event: Event): void;
}) {
	const [query, setQuery] = useState("");
	const search = useRef<HTMLInputElement>(null);
	const filtered = filterModels(groups, query);
	const now = useNowTick(groups.some((group) => group.usage?.fullUntilMs !== undefined));
	const word = t("settings.general.defaultProvider.auto");
	const showAuto = auto && word.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase());
	const other = fallback?.(query.trim().toLocaleLowerCase());
	const singleIssue = groups.length === 1 && !!groups[0].catalogIssue;
	const automatic = showAuto && (
		<LaunchOption
			label={word}
			disabled={auto.disabled}
			value=""
			restarts={auto.restarts}
			hint={auto.hint ?? t("work.launch.mostLeft")}
			checked={selected === null}
			unavailableReason={auto.unavailableReason}
			onSelect={auto.onSelect}
		/>
	);
	return (
		<div
			className="[[data-back]+&]:[--back-height:2.125rem]"
			onKeyDownCapture={(event) => {
				if (event.key !== "ArrowUp" || event.target === search.current) return;
				if (event.target === event.currentTarget.querySelector(modelAction)) {
					event.preventDefault();
					event.stopPropagation();
					search.current?.focus();
				}
			}}
		>
			<div className="sticky top-[calc(var(--back-height,0rem)-0.25rem)] z-20 flex h-10 items-center gap-1 border-b border-border bg-glass-pane px-2">
				<Search className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
				<Input
					ref={search}
					type="search"
					value={query}
					aria-label={t("work.launch.search")}
					placeholder={t("work.launch.search")}
					className="border-none bg-transparent px-1 focus-visible:ring-1 dark:bg-transparent"
					onChange={(event) => setQuery(event.target.value)}
					onKeyDown={(event) => {
						if (event.key === "Escape" || event.key === "ArrowLeft" && event.currentTarget.selectionStart === 0) return;
						event.stopPropagation();
						if (composingKey(event.nativeEvent)) return;
						if (event.key === "Enter") event.preventDefault();
						if (event.key !== "ArrowDown") return;
						event.preventDefault();
						event.currentTarget.closest('[role="menu"]')?.querySelector<HTMLElement>(modelAction)?.focus();
					}}
				/>
			</div>
			{!singleIssue && automatic}
			{filtered.map((group) => {
				const reading = group.catalogIssue?.failure !== "not_signed_in" && group.usage
					? launchUsage(group.usage, now) : undefined;
				const title = [group.label, group.quotaLabel ?? group.quotaGroup].filter(Boolean).join(" · ");
				const issue = group.catalogIssue;
				const entry = modelEntry(group, query, singleIssue, canUseTypedModel);
				const typed = entry?.name;
				return (
					<div
						key={launchGroupKey(group)}
						role="group"
						aria-label={title}
					>
						{(!singleIssue || entry || reading?.until) && (
							<DropdownMenuLabel className={groupHeading}>
								{!singleIssue && (
									<span className="flex justify-between gap-2">
										<span>{title}</span>
										{reading && !reading.until && <span className="text-right">{reading.label}</span>}
									</span>
								)}
								{reading?.until && (
									<span>{group.usage?.accountName} · <span className="whitespace-nowrap text-status-warn">{reading.until}</span></span>
								)}
								{entry && <span>{entry.reason}</span>}
							</DropdownMenuLabel>
						)}
						{issue?.failure === "not_signed_in" && (
							<DropdownMenuItem className="min-h-8 whitespace-normal wrap-anywhere" onSelect={() => issue.onSignIn()}>
								{t("agents.catalog.signInToProvider", { provider: group.label })}
							</DropdownMenuItem>
						)}
						{entry?.error && <p role="status" className="px-2 py-1 text-xs text-status-warn">{entry.error}</p>}
						{typed && (
							<LaunchOption
								label={t("work.launch.useModel", { model: typed })}
								checked={group.providerId === selected?.providerId && selected.model === typed}
								disabled={!!reading?.until}
								onSelect={(event) => onSelect(group.providerId, typed, event)}
							/>
						)}
						{group.models.map((option) => (
							<LaunchOption
								key={option.value}
								label={option.label}
								value={option.value}
								restarts={option.restarts}
								restartsBecause={option.restartsBecause}
								detail={option.effort}
								unavailableReason={option.unavailableReason}
								disabled={!!reading?.until}
								checked={group.providerId === selected?.providerId && selected.model === option.value}
								onSelect={(event) => onSelect(group.providerId, option.value, event)}
							/>
						))}
					</div>
				);
			})}
			{singleIssue && automatic}
			{other}
			{!showAuto && !filtered.length && !other && <DropdownMenuLabel>{t("common.noResults")}</DropdownMenuLabel>}
		</div>
	);
}
