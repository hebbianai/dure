// Settings › Appearance & language › Dictation (#4965): choose the local
// speech-to-text model once for Work, Chat and Quick message on this computer.
import { Check } from "lucide-react";
import { SettingsSection } from "@/components/settings/SettingsSection";
import {
	type DictationModelsController,
	useDictationModels,
} from "@/components/settings/useDictationModels";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { Titled } from "@/components/ui/tooltip";
import {
	describeDictationModelRow,
	dictationModelMeta,
	dictationModelSettingError,
} from "@/lib/dictation/dictationModels";
import { nativeDictation } from "@/lib/dictation/dictationProvider";
import { modelSize } from "@/lib/dictation/dictationText";
import { t } from "@/lib/i18n";

export function DictationModelSection({
	controller,
}: {
	/** Optional override for tests and fixtures. */
	controller?: DictationModelsController;
} = {}) {
	const hook = useDictationModels(!controller);
	const {
		state,
		pendingAction,
		actionError,
		selectModel,
		downloadModel,
		cancelDownload,
		removeModel,
	} = controller ?? hook;
	if (!controller && !nativeDictation.available()) return null;
	if (controller && !state) return null;

	const title = t("settings.general.dictation.model.title");
	const sectionLabel = t("settings.general.dictation.section");

	return (
		<SettingsSection label={sectionLabel} className="gap-4">
			<div data-setting={title} className="flex w-full flex-col gap-1.5">
				<span className="text-sm leading-snug font-medium text-foreground">{title}</span>
				<p className="break-words text-xs text-muted-foreground">
					{t("settings.general.dictation.model.desc")}
				</p>
			</div>

			{state && !state.supported ? (
				<ErrorText>{t("agents.chat.dictation.failure.unsupported")}</ErrorText>
			) : state ? (
				<ul
					aria-label={title}
					className="m-0 flex w-full list-none flex-col divide-y divide-border p-0"
				>
					{state.models.map((entry) => {
						const meta = dictationModelMeta(entry.id);
						const row = describeDictationModelRow(entry, state);
						const size = modelSize(entry.bytes);
						const nameId = `dictation-model-name-${entry.id}`;
						// Active models already show "✓ In use" on the title row, so the
						// metadata line reports disk install state without repeating it.
						const stateText =
							row.stateKind === "active" || row.stateKind === "installed"
								? t("settings.general.dictation.state.installed")
								: row.stateKind === "downloading"
									? t("settings.general.dictation.state.downloading", {
											percent: row.percent,
										})
									: t("settings.general.dictation.state.notDownloaded");
						const failureText = entry.downloadFailure
							? dictationModelSettingError(entry.downloadFailure)
							: null;

						return (
							<li
								key={entry.id}
								data-dictation-model={entry.id}
								className="flex flex-col gap-1.5 py-3 first:pt-1 last:pb-0"
							>
								<div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1.5">
									<div className="flex min-w-0 flex-wrap items-center gap-1.5">
										<Titled title={entry.fileName}>
											<span
												id={nameId}
												className="text-sm leading-snug font-medium text-foreground"
											>
												{meta.name}
											</span>
										</Titled>
										{entry.isDefault && (
											<Badge variant="secondary" size="sm">
												{t("settings.general.dictation.badge.default")}
											</Badge>
										)}
									</div>

									<div className="flex shrink-0 items-center gap-1.5">
										{row.canRemove && (
											<Button
												type="button"
												size="xs"
												variant="ghost"
												className="text-muted-foreground hover:text-foreground"
												title={t("settings.general.dictation.action.removeHint", { size })}
												aria-describedby={nameId}
												disabled={pendingAction}
												onClick={() => void removeModel(entry.id)}
											>
												{t("settings.general.dictation.action.remove")}
											</Button>
										)}
										{row.actionKind === "none" && (
											<span className="inline-flex items-center gap-1 text-xs font-medium text-foreground">
												<Check className="size-3.5" aria-hidden="true" />
												{t("settings.general.dictation.state.active")}
											</span>
										)}
										{row.actionKind === "use" && (
											<Button
												type="button"
												size="xs"
												variant="outline"
												aria-describedby={nameId}
												disabled={pendingAction}
												onClick={() => void selectModel(entry.id)}
											>
												{t("settings.general.dictation.action.use")}
											</Button>
										)}
										{row.actionKind === "download" && (
											<Button
												type="button"
												size="xs"
												variant="outline"
												aria-describedby={nameId}
												disabled={pendingAction || row.actionDisabled}
												onClick={() => void downloadModel(entry.id)}
											>
												{t("agents.chat.dictation.download")}
											</Button>
										)}
										{row.actionKind === "download_and_use" && (
											<Button
												type="button"
												size="xs"
												variant="outline"
												aria-describedby={nameId}
												disabled={pendingAction || row.actionDisabled}
												onClick={() => void downloadModel(entry.id)}
											>
												{t("settings.general.dictation.action.downloadAndUse")}
											</Button>
										)}
										{row.actionKind === "retry" && (
											<Button
												type="button"
												size="xs"
												variant="outline"
												aria-describedby={nameId}
												disabled={pendingAction || row.actionDisabled}
												onClick={() => void downloadModel(entry.id)}
											>
												{t("common.retry")}
											</Button>
										)}
										{row.actionKind === "cancel" && (
											<Button
												type="button"
												size="xs"
												variant="ghost"
												aria-describedby={nameId}
												disabled={pendingAction}
												onClick={() => void cancelDownload()}
											>
												{t("common.cancel")}
											</Button>
										)}
									</div>
								</div>

								<p className="text-xs text-muted-foreground">
									{size} ·{" "}
									{row.stateKind === "downloading" ? (
										<TextShimmer
											active
											className="inline-block align-bottom text-xs text-muted-foreground"
										>
											{stateText}
										</TextShimmer>
									) : (
										stateText
									)}
								</p>
								<p className="break-words text-xs text-muted-foreground">
									{t(meta.tradeoffKey)}
								</p>

								{failureText && (
									<ErrorText>
										{row.previousModelKept
											? `${failureText} ${t("settings.general.dictation.previousKept")}`
											: failureText}
									</ErrorText>
								)}
							</li>
						);
					})}
				</ul>
			) : null}

			{state?.busy && (
				<p role="status" className="text-xs text-muted-foreground">
					{t("settings.general.dictation.busy")}
				</p>
			)}

			{actionError && <ErrorText>{dictationModelSettingError(actionError)}</ErrorText>}
		</SettingsSection>
	);
}
