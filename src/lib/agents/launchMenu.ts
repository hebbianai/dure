import { t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";
import { quotaGroupForModel } from "@/lib/usage/quotaGroup";
import { isProviderModelSelection } from "../../../cli/lib/contracts/provider-launch-selection.mjs";
import { type WorkLevel, workLevels } from "../../../cli/lib/contracts/work-levels.mjs";

export { type WorkLevel, workLevels };
export type LaunchChoice = WorkLevel | "auto" | null;
export type LaunchSurface = "new" | "running" | "settings";
export type LaunchField = "work" | "model" | "effort" | "account" | "computer" | "permissions" | "reportsTo";

export function workLabel(level: WorkLevel | null): string {
	switch (level) {
		case "hard": return t("work.launch.hard");
		case "medium": return t("work.launch.medium");
		case "easy": return t("work.launch.easy");
		case null: return t("work.launch.none");
	}
}

export function choiceDescription(choice: LaunchChoice) {
	switch (choice) {
		case "hard": return t("work.launch.hardDescription");
		case "medium": return t("work.launch.mediumDescription");
		case "easy": return t("work.launch.easyDescription");
		case "auto": return t("settings.general.defaultProvider.desc");
		case null: return undefined;
	}
}

export function launchFieldLabel(field: LaunchField) {
	switch (field) {
		case "work": return t("work.launch.work");
		case "model": return t("agents.chat.modelLabel");
		case "effort": return t("work.launch.effortLabel");
		case "account": return t("work.new.account");
		case "computer": return t("work.side.terminal.computerLabel");
		case "permissions": return t("agents.chat.permissionLabel");
		case "reportsTo": return t("work.new.reportsTo");
	}
}

const fields: LaunchField[] = ["work", "model", "effort", "account", "computer", "permissions", "reportsTo"];

// Availability comes from the caller's actual commands, including the Host
// capability for Work and whether a running surface can switch accounts.
export function launchRows(
	surface: LaunchSurface,
	choice: LaunchChoice,
	available: Partial<Record<LaunchField, unknown>>,
) {
	return fields.filter((field) => {
		if (!available[field]) return false;
		if (surface === "settings") return field === "model" || field === "effort";
		if (surface === "running") return field !== "work" && field !== "computer" && field !== "reportsTo";
		return choice !== "auto" || (field !== "account" && field !== "effort");
	});
}

export function besidePill(
	rows: readonly LaunchField[],
	values: Partial<Record<LaunchField, { beside?: string }>>,
) {
	return rows.flatMap((field) => {
		const value = values[field]?.beside;
		if (!value || field === "model" || field === "work") return [];
		return [{ field, label: field === "effort" ? t("work.launch.effortOverride", { effort: value }) : value }];
	});
}

export function pillNeedsLine(boxWidth: number, pillWidth: number, otherControlsWidth: number) {
	return boxWidth < pillWidth + otherControlsWidth;
}

export function submenuFits(menu: Pick<DOMRect, "left" | "right" | "width">, windowWidth: number, gap: number) {
	return Math.max(menu.left, windowWidth - menu.right) >= menu.width + gap;
}

export interface LaunchUsage {
	accountName: string;
	leftPercent?: number | null;
	/** When a known full limit expires, the reading is stale until refreshed. */
	fullUntilMs?: number;
}

export function launchUsage(usage: LaunchUsage, nowMs: number) {
	const { accountName, leftPercent, fullUntilMs } = usage;
	if (fullUntilMs !== undefined) {
		if (fullUntilMs <= nowMs) return { label: accountName };
		const until = t("work.launch.accountLimit", { time: momentLabel(fullUntilMs, nowMs) });
		return { label: [accountName, until].join(" · "), until };
	}
	const left = leftPercent == null ? "" : t("work.launch.left", { percent: leftPercent });
	return { label: [accountName, left].filter(Boolean).join(" · ") };
}

export interface LaunchModel {
	value: string;
	label: string;
	effort?: string;
	restarts?: boolean;
	restartsBecause?: string;
	unavailableReason?: string;
}

export interface LaunchModelGroup {
	providerId: string;
	label: string;
	quotaGroup?: string;
	quotaLabel?: string;
	usage?: LaunchUsage;
	models: readonly LaunchModel[];
	/** The owning surface supplies the catalog capability or its existing login action. */
	catalogIssue?:
		| { failure: "version_unsupported"; allowCustomModel: boolean }
		| { failure: "not_signed_in"; onSignIn(): void };
}

export interface LaunchQuotaReading {
	quotaGroup: string;
	label?: string;
	usage?: LaunchUsage;
}

/** Use the same group identity as the account menu. A model that cannot be
 * matched unambiguously gets no other group's reading. */
export function splitQuotaGroups<Model extends LaunchModel>(
	service: { providerId: string; label: string; models: readonly Model[] },
	readings: readonly LaunchQuotaReading[],
) {
	const names = readings.map(({ quotaGroup }) => quotaGroup);
	const models = new Map<string | null, Model[]>();
	for (const model of service.models) {
		const group = quotaGroupForModel(model.value, names);
		const list = models.get(group) ?? [];
		list.push(model);
		models.set(group, list);
	}
	return [...readings, { quotaGroup: undefined, label: undefined, usage: undefined }].flatMap(({ quotaGroup, label, usage }) => {
		const entries = models.get(quotaGroup ?? null);
		return entries ? [{ providerId: service.providerId, label: service.label, quotaGroup, ...(label ? { quotaLabel: label } : {}), usage, models: entries }] : [];
	});
}

export function launchGroupKey(group: LaunchModelGroup) {
	return JSON.stringify([group.providerId, group.quotaGroup]);
}

export function selectedGroupUsage(groups: readonly LaunchModelGroup[], selected: { providerId: string; model: string }) {
	return groups.find((group) => group.providerId === selected.providerId &&
		group.models.some((model) => model.value === selected.model))?.usage;
}

export function filterModels(groups: readonly LaunchModelGroup[], query: string) {
	const search = query.trim().toLocaleLowerCase();
	return groups.flatMap((group) => {
		// A failed read still has an explanation or action, but cached rows
		// from an earlier login must not be selectable.
		if (group.catalogIssue) return [{ ...group, models: [] }];
		const models = group.models.filter(({ value, label }) =>
			[group.label, group.quotaLabel ?? group.quotaGroup, label, value].some((text) => text?.toLocaleLowerCase().includes(search)),
		);
		return models.length ? [{ ...group, models }] : [];
	});
}

export function modelEntry(
	group: LaunchModelGroup,
	query: string,
	single: boolean,
	canUseTypedModel?: (providerId: string, model: string) => boolean,
) {
	const issue = group.catalogIssue;
	if (issue?.failure !== "version_unsupported") return;
	const provider = group.label;
	const name = query.trim();
	if (!issue.allowCustomModel || (canUseTypedModel && !canUseTypedModel(group.providerId, name))) {
		return { reason: single ? t("work.launch.catalogUpdate", { provider }) : t("work.launch.catalogGroupUpdate") };
	}
	const reason = single
		? t("work.launch.catalogVersion", { provider })
		: t("work.launch.catalogGroupVersion");
	if (!name) return { reason };
	return isProviderModelSelection(name)
		? { reason, name }
		: { reason, error: t("agents.catalog.customModelInvalid") };
}
