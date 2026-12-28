// Settings › Appearance & language › Dictation (#4965): choose the local
// speech-to-text model once for Work, Chat and Quick Message on this computer.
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
import {
	describeDictationModelRow,
	dictationModelMeta,
} from "@/lib/dictation/dictationModels";
import { dictationFailure, modelSize } from "@/lib/dictation/dictationText";
import { t } from "@/lib/i18n";

export function DictationModelSection({
	controller,
}: {
	/** Optional override for tests and fixtures. */
	controller?: DictationModelsController;
} = {}) {
	const hook = useDictationModels(!controller);
	const { state, pendingAction, actionError, selectModel, downloadModel, cancelDownload } =
		controller ?? hook;
	if (!state) return null;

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

			{!state.supported ? (
				<ErrorText role="alert" className="text-xs">
					{t("agents.chat.dictation.failure.unsupported")}
				</ErrorText>
			) : (
				<ul
					aria-label={title}
					className="m-0 flex w-full list-none flex-col divide-y divide-border p-0"
				>
					{state.models.map((entry) => {
						const meta = dictationModelMeta(entry.id);
						const row = describeDictationModelRow(entry, state);
						const size = modelSize(entry.bytes);
						const stateText =
							row.stateKind === "active"
								? t("settings.general.dictation.state.active")
								: row.stateKind === "installed"
									? t("settings.general.dictation.state.installed")
									: row.stateKind === "downloading"
										? t("settings.general.dictation.state.downloading", {
												percent: row.percent,
											})
										: t("settings.general.dictation.state.notDownloaded");
						const failureText = entry.downloadFailure
							? dictationFailure(entry.downloadFailure).text
							: null;

						return (
							<li
								key={entry.id}
								data-dictation-model={entry.id}
								className="flex flex-col gap-1.5 py-3 first:pt-1 last:pb-0"
							>
								<div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-2">
									<div className="flex min-w-0 flex-1 flex-col gap-1">
										<div className="flex flex-wrap items-center gap-1.5">
											<span className="text-sm leading-snug font-medium text-foreground">
												{meta.name}
											</span>
											{entry.isDefault && (
												<Badge variant="secondary" size="sm">
													{t("settings.general.dictation.badge.default")}
												</Badge>
											)}
										</div>
										<p className="text-xs text-muted-foreground">
											{size} ·{" "}
											{row.stateKind === "downloading" ? (
												<TextShimmer active className="inline text-xs text-muted-foreground">
													{stateText}
												</TextShimmer>
											) : (
												stateText
											)}
										</p>
										<p className="break-words text-xs text-muted-foreground">
											{t(meta.tradeoffKey)}
										</p>
									</div>

									<div className="flex shrink-0 items-center gap-1.5 pt-0.5">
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
												disabled={pendingAction}
												onClick={() => void cancelDownload()}
											>
												{t("common.cancel")}
											</Button>
										)}
									</div>
								</div>

								{failureText && (
									<ErrorText role="alert" className="text-xs">
										{row.previousModelKept
											? `${failureText} ${t("settings.general.dictation.previousKept")}`
											: failureText}
									</ErrorText>
								)}
							</li>
						);
					})}
				</ul>
			)}

			{state.busy && (
				<p role="status" className="text-xs text-muted-foreground">
					{t("settings.general.dictation.busy")}
				</p>
			)}

			{actionError && (
				<ErrorText role="alert" className="text-xs">
					{dictationFailure(actionError).text}
				</ErrorText>
			)}
		</SettingsSection>
	);
}
