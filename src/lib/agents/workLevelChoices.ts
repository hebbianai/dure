import type { LaunchModel, LaunchModelGroup, WorkLevel } from "@/lib/agents/launchMenu";
import { effortLabel } from "@/lib/agents/providerModels";
import { listOf, sentences, t } from "@/lib/i18n";
import type { workLevelSuggestions } from "@/lib/agents/workLevelSuggestions";
import { type DureBackendRouteAuthorityV1, sameDureBackendRouteAuthority } from "@/lib/ipc/dureBackendRoute";
import type { WorkChoice, WorkEffort, WorkLevelsV1, WorkLists } from "../../../cli/lib/contracts/work-levels.mjs";

export type { WorkChoice, WorkLists };

export interface WorkModel extends LaunchModel {
	readonly efforts: readonly string[];
	/** Supplied by the catalog for this level, never inferred from the ladder. */
	readonly suggestedEffort?: WorkChoice["effort"];
	readonly auto?: Extract<WorkEffort, { kind: "auto" }>;
}

export interface WorkCatalogGroup extends LaunchModelGroup {
	/** Only current effort metadata from the catalog, including any models
	 * known by name when the installed program cannot enumerate them. */
	readonly models: readonly WorkModel[];
}

/** Only suggestions confirmed for the exact target and login are included.
 * Catalog metadata remains available for manual choices independently. */
export type WorkSuggestionResult = Omit<ReturnType<typeof workLevelSuggestions>, "suggestions"> & { suggestions: WorkLists };

export interface WorkLevelView extends Pick<WorkLevelsV1, "revision" | "levels"> {
	readonly routeAuthority: DureBackendRouteAuthorityV1;
	/** Retain the original result for the client's first-edit check. */
	readonly suggestionResult: WorkSuggestionResult;
	readonly catalog: Record<WorkLevel, readonly WorkCatalogGroup[]>;
}

export function workLevelsForTarget(
	profileId: string,
	authority: DureBackendRouteAuthorityV1 | undefined,
	view: WorkLevelView | undefined,
) {
	if (!authority || authority.profileId !== profileId || !view) return;
	if (!sameDureBackendRouteAuthority(authority, view.routeAuthority)) return;
	return view;
}

/** A draft belongs to the exact backend and document it was opened on. */
export function workLevelDraftKey({ routeAuthority, revision }: WorkLevelView) {
	const { profileId, backend, revision: routeRevision, target } = routeAuthority;
	const remote = target.source === "ssh" ? target.remote : undefined;
	return JSON.stringify([profileId, backend.id, backend.generation, routeRevision,
		target.source, target.hostId, remote?.host, remote?.port, remote?.user, revision]);
}

export function workSuggestionNotice({ suggestionResult, catalog }: WorkLevelView, computer?: string) {
	const { complete, pending, unconfirmed, failed } = suggestionResult;
	if (complete) return;
	const groups = Object.values(catalog).flat();
	const names = (ids: readonly string[]) => listOf([...new Set(ids)].map((id) =>
		groups.find((group) => group.providerId === id)?.label ?? id));
	if (pending.length) {
		return { text: t("work.launch.suggestionsWaiting", { providers: names(pending) }) };
	}
	const lines: string[] = [];
	if (unconfirmed.length) {
		const providers = names(unconfirmed);
		lines.push(computer ? t("work.launch.signInUnconfirmedOnComputer", { providers, computer })
			: t("work.launch.signInUnconfirmed", { providers }));
	}
	if (failed.length) {
		const providers = names(failed);
		lines.push(computer ? t("work.launch.suggestionsFailedOnComputer", { providers, computer })
			: t("work.launch.suggestionsFailed", { providers }));
	}
	if (!lines.length) return { text: t("common.loading") };
	lines.push(t("work.launch.unsetSuggestions"));
	return {
		text: sentences(lines),
		edit: t("work.launch.editWithout", { providers: names([...unconfirmed, ...failed]) }),
		retry: failed.length > 0,
	};
}

export function displayedChoices(level: WorkLevel, saved: WorkLists, suggestions: WorkLists) {
	return saved[level] ?? suggestions[level] ?? [];
}

/** Compare the actual entries, including both ends of an Auto range.
 * Field order in a saved effort may differ from the catalog's. */
export function differsFromSuggestion(level: WorkLevel, saved: WorkLists, suggestions: WorkLists) {
	const choices = saved[level];
	if (!choices) return false;
	const suggested = suggestions[level] ?? [];
	return choices.length !== suggested.length || choices.some(({ providerId, model, effort }, index) => {
		const entry = suggested[index];
		return providerId !== entry.providerId || model !== entry.model ||
			Object.keys(effort).length !== Object.keys(entry.effort).length ||
			Object.entries(effort).some(([key, value]) => entry.effort[key] !== value);
	});
}

/** A level update contains all its original entries except the one edited.
 * Reset is separate from deleting the last choice, which saves an empty list. */
export function editChoice(list: readonly WorkChoice[], index: number, replacement: WorkChoice | null) {
	const edited = list.slice();
	if (!replacement) {
		edited.splice(index, 1);
		return edited;
	}
	const previous = list[index];
	// Editing effort keeps extensions on this choice. A different model
	// starts with its own metadata, as does a different effort mode.
	if (previous.providerId === replacement.providerId && previous.model === replacement.model) {
		const effort = previous.effort.kind === replacement.effort.kind
			? { ...previous.effort, ...replacement.effort }
			: replacement.effort;
		edited[index] = { ...previous, ...replacement, effort };
	} else {
		edited[index] = replacement;
	}
	return edited;
}

export function workModel(catalog: readonly WorkCatalogGroup[], providerId: string, value: string) {
	for (const group of catalog) {
		if (group.providerId !== providerId) continue;
		const issue = group.catalogIssue;
		if (issue && (issue.failure === "not_signed_in" || !issue.allowCustomModel)) continue;
		const model = group.models.find((item) => item.value === value);
		if (model) return model;
	}
}

export function hasWorkEfforts(model: WorkModel | undefined): model is WorkModel {
	return !!model && !model.unavailableReason && model.efforts.length > 0;
}

export function workChip(choice: WorkChoice, catalog: readonly WorkCatalogGroup[]) {
	const model = workModel(catalog, choice.providerId, choice.model);
	const { effort } = choice;
	const supports = (value: unknown) => typeof value === "string" && model?.efforts.includes(value);
	const fixed = effort.kind === "fixed" && typeof effort.value === "string" ? effort.value : undefined;
	const auto = effort.kind === "auto";
	const supported = auto ? supports(effort.low) && supports(effort.high) : supports(fixed);
	return {
		provider: catalog.find((service) => service.providerId === choice.providerId)?.label ?? choice.providerId,
		label: model?.label ?? choice.model,
		effort: auto ? t("settings.general.defaultProvider.auto") : fixed ? effortLabel(fixed) : effort.kind,
		selectedEffort: auto && supported ? null : fixed,
		unavailable: !supported || !!model?.unavailableReason,
		model,
	};
}
