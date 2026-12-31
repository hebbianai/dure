import { useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { AgentLaunchMenu } from "@/components/agents/AgentLaunchMenu";
import { LaunchEffortOptions, LaunchModelList } from "@/components/agents/LaunchMenuOptions";
import { BackendServerSelect } from "@/components/common/BackendServerSelect";
import { SectionTitle, SettingsSection } from "@/components/settings/SettingsSection";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator } from "@/components/ui/dropdown-menu";
import { type WorkLevel, workLabel, workLevels } from "@/lib/agents/launchMenu";
import { effortLabel } from "@/lib/agents/providerModels";
import {
	differsFromSuggestion,
	displayedChoices,
	editChoice,
	hasWorkEfforts,
	type WorkCatalogGroup,
	type WorkChoice,
	workChip,
	workLevelDraftKey,
	workLevelsForTarget,
	type WorkLevelView,
	workModel,
	type WorkModel,
	type WorkSuggestionResult,
	workSuggestionNotice,
} from "@/lib/agents/workLevelChoices";
import { t } from "@/lib/i18n";
import type { DureBackendProfileChoice, DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { workLevelStorageAvailable } from "@/lib/ipc/dureWorkLevels";
import type { WorkLevelEditV1 } from "../../../cli/lib/contracts/work-levels.mjs";

interface Props {
	/** The caller owns the selected route and reads. */
	profiles: DureBackendProfileSummary[];
	backendId: string;
	profileLabel(profile: DureBackendProfileChoice): string;
	onBackendChange(id: string): void;
	onRetry(): void;
	routeAuthority?: DureBackendRouteAuthorityV1;
	view?: WorkLevelView;
	failedProfileId?: string;
	disabled?: boolean;
	onChange(authority: DureBackendRouteAuthorityV1, expectedRevision: number, level: WorkLevel,
		change: WorkLevelEditV1["change"], accepted?: WorkSuggestionResult): void;
}

function ChoiceMenu({ item, catalog, level, unavailableReason, waitingDescriptionId, disabled, onChange }: {
	item?: { choice: WorkChoice; chip: ReturnType<typeof workChip> };
	unavailableReason?: string;
	waitingDescriptionId?: string;
	catalog: readonly WorkCatalogGroup[];
	level: WorkLevel;
	disabled?: boolean;
	onChange(choice: WorkChoice | null): void;
}) {
	const [draft, setDraft] = useState<{ providerId: string; model: WorkModel }>();
	const chip = item?.chip;
	const choice = item?.choice;
	const options = (model: WorkModel, providerId: string, value?: string | null) => (
		<LaunchEffortOptions
			value={value}
			options={model.efforts.map((effort) => ({ value: effort, label: effortLabel(effort) }))}
			auto={model.auto && {}}
			onSelect={(selected) => {
				const effort = selected === null ? model.auto : { kind: "fixed", value: selected };
				if (effort) onChange({ providerId, model: model.value, effort });
			}}
		/>
	);
	const modelList = draft ? (
		<>
			<DropdownMenuLabel>{draft.model.label} · {t("work.launch.effortLabel")}</DropdownMenuLabel>
			{options(draft.model, draft.providerId)}
		</>
	) : (
		<LaunchModelList
			groups={catalog}
			canUseTypedModel={(providerId, name) => hasWorkEfforts(workModel(catalog, providerId, name))}
			selected={choice}
			onSelect={(providerId, value, event) => {
				const model = workModel(catalog, providerId, value);
				if (!hasWorkEfforts(model)) return;
				if (choice?.providerId === providerId && choice.model === value && !chip?.unavailable) return;
				if (model.suggestedEffort) {
					onChange({ providerId, model: value, effort: model.suggestedEffort });
				} else {
					// A model outside the suggestion needs a deliberate effort.
					event.preventDefault();
					setDraft({ providerId, model });
				}
			}}
		/>
	);
	return (
		<AgentLaunchMenu
			surface="settings"
			model={chip ? (chip.unavailable ? `${chip.provider} · ${chip.label}` : chip.label) : ""}
			effort={chip?.effort}
			unavailableReason={unavailableReason}
			waitingDescriptionId={waitingDescriptionId}
			disabled={disabled}
			addLabel={choice ? undefined : t("work.launch.add", { level: workLabel(level) })}
			onOpenChange={(open) => { if (!open) setDraft(undefined); }}
			rows={{
				model: { value: chip?.label ?? "", content: modelList, onBack: draft ? () => setDraft(undefined) : undefined },
				effort: choice && chip && hasWorkEfforts(chip.model) ? {
					value: chip.effort,
					content: options(chip.model, choice.providerId, chip.selectedEffort),
				} : undefined,
			}}
			footer={choice && (
				<>
					<DropdownMenuSeparator />
					<DropdownMenuItem onSelect={() => onChange(null)}>{t("common.remove")}</DropdownMenuItem>
				</>
			)}
		/>
	);
}

function LevelRow({ label, children }: { label: string; children?: ReactNode }) {
	const row = useRef<HTMLDivElement>(null);
	const waiting = children == null;
	useLayoutEffect(() => {
		const node = row.current;
		if (!node || waiting) return;
		// Retain only the height while switching. No previous chips, including
		// open portals or accessibility text, stay under the next computer.
		const measure = () => node.style.setProperty("--row-height", `${node.offsetHeight}px`);
		measure();
		if (typeof ResizeObserver === "undefined") return;
		const observer = new ResizeObserver(measure);
		observer.observe(node);
		return () => observer.disconnect();
	}, [waiting]);
	return (
		<div ref={row} role="group" aria-label={label} aria-busy={waiting}
			className="flex min-w-0 flex-col gap-1 aria-busy:min-h-[var(--row-height,3.75rem)] @sm/levels:flex-row @sm/levels:gap-2 @sm/levels:aria-busy:min-h-[var(--row-height,1.75rem)]">
			<span className="shrink-0 py-1 text-sm @sm/levels:w-20">{label}</span>
			{children}
		</div>
	);
}

export function WorkLevelSettings({
	profiles, backendId, profileLabel, onBackendChange, onRetry, routeAuthority, view, failedProfileId, disabled, onChange,
}: Props) {
	const noticeId = useId();
	const [accepted, accept] = useState<WorkLevelView>();
	const available = profiles.filter(workLevelStorageAvailable);
	const profile = available.find((item) => item.id === backendId);
	const server = profile?.kind === "ssh" ? { computer: profileLabel(profile) } : undefined;
	const failed = failedProfileId === backendId;
	const current = profile && !failed ? workLevelsForTarget(backendId, routeAuthority, view) : undefined;
	const notice = current && workSuggestionNotice(current, server?.computer);
	const acceptedHere = !!current && !!notice?.edit &&
		workLevelsForTarget(backendId, routeAuthority, accepted)?.suggestionResult === current.suggestionResult;
	useLayoutEffect(() => {
		if (accepted && !acceptedHere) accept(undefined);
	}, [accepted, acceptedHere]);
	if (!profile) return null;
	const unavailableReason = server ? t("work.launch.unavailableOnComputer", server) : t("work.launch.unavailable");
	const unavailableHint = server ? t("work.launch.unavailableHintOnComputer", server) : t("work.launch.unavailableHint");
	return (
		<SettingsSection className="@container/levels gap-3">
			<div className="flex items-center justify-between gap-2">
				<SectionTitle title={t("work.launch.title")} />
				{available.length > 1 && (
					<div className="min-w-0 max-w-[60%] [&_label]:sr-only">
						<BackendServerSelect
							profiles={available}
							value={backendId}
							label={t("settings.recovery.server")}
							labelOf={profileLabel}
							onChange={onBackendChange}
							disabled={disabled}
						/>
					</div>
				)}
			</div>
			{notice && (
				<div className="flex flex-col gap-1 text-xs text-muted-foreground">
					<p id={noticeId} role="status" className="wrap-anywhere">{notice.text}</p>
					{(notice.retry || (notice.edit && !acceptedHere)) && (
						<div className="flex flex-wrap items-center gap-x-3">
							{notice.edit && !acceptedHere && (
								<Button variant="link" type="button" size="xs" wrap disabled={disabled}
									className="max-w-full border-0 px-0 text-left font-normal wrap-anywhere"
									onClick={() => accept(current)}>{notice.edit}</Button>
							)}
							{notice.retry && (
								<Button variant="link" type="button" size="xs" disabled={disabled}
									className="border-0 px-0 font-normal" onClick={onRetry}>{t("work.launch.retry")}</Button>
							)}
						</div>
					)}
				</div>
			)}
			{failed ? (
				<p role="status" className="text-xs text-muted-foreground wrap-anywhere">
					{t("settings.agents.offline", { computer: profileLabel(profile) })}
				</p>
			) : workLevels.map((level) => {
				const label = workLabel(level);
				if (!current) return <LevelRow key={level} label={label} />;
				const { levels: saved, suggestionResult, catalog, revision, routeAuthority: authority } = current;
				const { suggestions } = suggestionResult;
				const unset = saved[level] === undefined;
				const waitingDescriptionId = unset && notice && !acceptedHere ? noticeId : undefined;
				const save = (change: WorkLevelEditV1["change"]) => {
					if (disabled || waitingDescriptionId) return;
					onChange(authority, revision, level, change, unset && acceptedHere ? suggestionResult : undefined);
				};
				const list = displayedChoices(level, saved, suggestions);
				const items = list.map((choice) => ({ choice, chip: workChip(choice, catalog[level]) }));
				const add = (
					<ChoiceMenu
						level={level}
						waitingDescriptionId={waitingDescriptionId}
						catalog={catalog[level]}
						disabled={disabled}
						onChange={(choice) => { if (choice) save({ kind: "set", choices: [...list, choice] }); }}
					/>
				);
				return (
					<LevelRow key={level} label={label}>
						<div key={workLevelDraftKey(current)} className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
							{items.map((item, index) => (
								<div
									key={JSON.stringify([item.choice.providerId, item.choice.model, index])}
									className="flex min-w-0 max-w-full items-center gap-2"
								>
									<ChoiceMenu
										item={item}
										waitingDescriptionId={waitingDescriptionId}
										unavailableReason={item.chip.unavailable ? unavailableReason : undefined}
										level={level}
										catalog={catalog[level]}
										disabled={disabled}
										onChange={(replacement) => save({ kind: "set", choices: editChoice(list, index, replacement) })}
									/>
									{index === items.length - 1 && add}
								</div>
							))}
							{!items.length && add}
							{items.some(({ chip }) => chip.unavailable) && (
								<p className="basis-full text-xs text-muted-foreground wrap-anywhere">{unavailableHint}</p>
							)}
							{differsFromSuggestion(level, saved, suggestions) && (
								<div className="basis-full">
									<Button
										type="button"
										variant="link"
										size="xs"
										className="border-0 px-0 font-normal text-muted-foreground"
										disabled={disabled}
										onClick={() => save({ kind: "reset" })}
									>
										{t("work.launch.reset")}
									</Button>
								</div>
							)}
						</div>
					</LevelRow>
				);
			})}
			{!failed && <p className="text-xs text-muted-foreground @sm/levels:ml-[5.5rem]">{t("work.launch.hint")}</p>}
		</SettingsSection>
	);
}
