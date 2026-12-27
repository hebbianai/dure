import {
	CircleAlert,
	GitCompareArrows,
	Settings2,
	ShieldCheck,
} from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { EmptyHint, LoadingRow } from "@/components/common/StatusBlocks";
import { PluginMark } from "@/components/plugins/PluginMark";
import {
	refreshPluginViewCatalog,
	usePluginViewCatalog,
} from "@/components/plugins/usePluginViewCatalog";
import { usePluginsSettingsState } from "@/components/settings/usePluginsSettingsState";
import { DurePluginSettingsDialog } from "@/components/sidebar/DurePluginSettingsDialog";
import { Alert } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { InsetPanel } from "@/components/ui/inset-panel";
import { RefreshButton } from "@/components/ui/refresh-button";
import { SearchField } from "@/components/ui/search-field";
import { t } from "@/lib/i18n";
import {
	agentIntegrationNames,
	type DurePluginCatalogEntry,
	type DurePluginCatalogOutcomeV2,
	isDurePluginSupported,
	pluginCatalogOutcomeKey,
	pluginDescription,
} from "@/lib/plugins/durePlugins";
import { pluginMarkIcon } from "@/lib/plugins/pluginMark";
import { cn } from "@/lib/utils";

const INTEGRATION_LABELS: Record<string, string> = {
	codex: "Codex",
	claude: "Claude Code",
};

function integrationLabel(adapter: string): string {
	return INTEGRATION_LABELS[adapter] ?? adapter;
}

function outcomeTitle(outcome: DurePluginCatalogOutcomeV2): string {
	if (outcome.status === "available") return outcome.entry.manifest.display_name;
	if (outcome.status === "conflict") return outcome.plugin_id;
	return (
		outcome.manifest?.display_name ??
		`${outcome.identity.source_id} · ${outcome.identity.candidate_id}`
	);
}

function outcomeDescription(outcome: DurePluginCatalogOutcomeV2): string {
	if (outcome.status === "available") return pluginDescription(outcome.entry);
	if (outcome.status === "conflict") {
		return t("sidebar.plugins.duplicateFound");
	}
	return t("sidebar.plugins.unavailable");
}

function outcomeMeta(outcome: DurePluginCatalogOutcomeV2): string[] {
	if (outcome.status === "available") {
		const parts = [
			outcome.entry.installed
				? t("common.installed")
				: t("sidebar.plugins.available"),
			`v${outcome.entry.manifest.version}`,
		];
		if (outcome.entry.distribution === "bundled") {
			parts.push(t("sidebar.plugins.builtIn"));
		}
		return parts;
	}
	if (outcome.status === "conflict") {
		return [
			t("sidebar.plugins.packageCandidates", { n: outcome.candidates.length }),
			t("common.conflict"),
		];
	}
	return [
		outcome.manifest
			? `v${outcome.manifest.version}`
			: outcome.identity.candidate_id,
		t("common.unavailable"),
	];
}

function rejectedReason(
	outcome: Extract<DurePluginCatalogOutcomeV2, { status: "rejected" }>,
): string {
	if (outcome.reason.kind === "incompatible") {
		return t("sidebar.plugins.incompatible");
	}
	if (outcome.reason.kind === "catalog_policy_unavailable") {
		return t("sidebar.plugins.sourcePolicyUnavailable");
	}
	if (outcome.reason.kind === "invalid_contribution") {
		return t("sidebar.plugins.contributionLoadFailed");
	}
	return t("sidebar.plugins.packageReadFailed");
}

function availableEntry(
	outcome: DurePluginCatalogOutcomeV2 | undefined,
): DurePluginCatalogEntry | undefined {
	return outcome?.status === "available" ? outcome.entry : undefined;
}

function settingsTargetFingerprint(
	outcome: DurePluginCatalogOutcomeV2 | undefined,
): string | null {
	if (outcome?.status !== "available") return null;
	return JSON.stringify([
		outcome.identity.source_id,
		outcome.identity.candidate_id,
		outcome.entry.manifest.id,
		outcome.entry.manifest.version,
		outcome.entry.settings_contribution,
	]);
}

interface PluginSettingsTarget {
	outcomeKey: string;
	fingerprint: string;
}

/** Dure plugin catalog management inside Settings → Agents (#4620). */
export function PluginsSettingsSection() {
	const { workspaceScopeKey, workspaceRoot } = usePluginsSettingsState();
	const { snapshot: catalog, loadState, error } = usePluginViewCatalog();
	const loading = loadState === "loading";
	const [query, setQuery] = useState("");
	const [settingsTarget, setSettingsTarget] =
		useState<PluginSettingsTarget | null>(null);

	const settingsTargetOutcome = catalog?.outcomes.find(
		(outcome) => pluginCatalogOutcomeKey(outcome) === settingsTarget?.outcomeKey,
	);
	const settingsDialogEntry =
		settingsTarget &&
		settingsTargetFingerprint(settingsTargetOutcome) ===
			settingsTarget.fingerprint
			? availableEntry(settingsTargetOutcome)
			: undefined;

	useEffect(() => {
		if (settingsTarget && catalog && !settingsDialogEntry) {
			setSettingsTarget(null);
		}
	}, [catalog, settingsDialogEntry, settingsTarget]);

	const visible = useMemo(() => {
		const normalized = query.trim().toLowerCase();
		if (!normalized) return catalog?.outcomes ?? [];
		return (catalog?.outcomes ?? []).filter((outcome) => {
			const searchable = [
				outcomeTitle(outcome),
				outcomeDescription(outcome),
				outcome.status === "available" ? outcome.entry.manifest.id : null,
				outcome.status === "conflict" ? outcome.plugin_id : null,
				outcome.status === "rejected" ? outcome.manifest?.id ?? null : null,
				outcome.status === "rejected" ? outcome.identity.source_id : null,
				outcome.status === "rejected" ? outcome.identity.candidate_id : null,
			];
			return searchable.some((value) =>
				value?.toLowerCase().includes(normalized),
			);
		});
	}, [catalog, query]);

	return (
		<div className="flex w-full flex-col gap-3">
			<div className="flex items-center gap-2">
				<SearchField
					className="min-w-0 flex-1"
					inputClassName="h-8"
					placeholder={t("sidebar.plugins.search")}
					value={query}
					onClear={() => setQuery("")}
					onChange={(event) => setQuery(event.target.value)}
				/>
				<RefreshButton
					busy={loading}
					onClick={() => void refreshPluginViewCatalog()}
				/>
			</div>

			{error && (
				<Alert icon={false} className="text-xs">
					{error}
				</Alert>
			)}

			{catalog === null && (loadState === "idle" || loading) ? (
				<LoadingRow className="py-4">{t("common.loading")}</LoadingRow>
			) : (
				<div className="flex flex-col gap-3">
					{visible.map((outcome) => {
						const key = pluginCatalogOutcomeKey(outcome);
						const metaText = outcomeMeta(outcome).join(" · ");

						if (outcome.status === "available") {
							const { entry } = outcome;
							const integrations = agentIntegrationNames(entry).map(
								integrationLabel,
							);
							const supported = isDurePluginSupported(entry);
							return (
								<InsetPanel
									key={key}
									data-plugin-id={entry.manifest.id}
									className="flex flex-col gap-2.5 rounded-lg p-3.5"
								>
									<div className="flex items-start gap-3">
										<div className="flex size-9 shrink-0 items-center justify-center rounded-lg bg-primary/12 text-primary">
											<PluginMark
												icon={pluginMarkIcon(entry)}
												className="size-4.5"
											/>
										</div>
										<div className="min-w-0 flex-1">
											<div className="text-sm font-medium text-foreground">
												{entry.manifest.display_name}
											</div>
											<div className="mt-0.5 flex items-center gap-1.5">
												{entry.installed && (
													<span
														aria-hidden="true"
														className="size-1.5 shrink-0 rounded-full bg-foreground"
													/>
												)}
												<span className="font-mono text-2xs text-muted-foreground">
													{metaText}
												</span>
											</div>
										</div>
										<Button
											type="button"
											variant="outline"
											size="sm"
											className="h-8 shrink-0"
											aria-label={`${entry.manifest.display_name} · ${t("sidebar.plugins.settingsTitle")}`}
											onClick={() => {
												const fingerprint = settingsTargetFingerprint(outcome);
												if (fingerprint) {
													setSettingsTarget({
														outcomeKey: key,
														fingerprint,
													});
												}
											}}
										>
											<Settings2 aria-hidden="true" className="size-3.5" />
											{t("sidebar.plugins.settingsTitle")}
										</Button>
									</div>

									<p className="text-xs leading-5 text-muted-foreground">
										{pluginDescription(entry)}
									</p>

									<div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
										<span className="inline-flex items-center gap-1.5">
											<ShieldCheck
												aria-hidden="true"
												className={cn(
													"size-3.5 shrink-0",
													supported ? "text-status-ok" : "text-destructive",
												)}
											/>
											{supported
												? t("sidebar.plugins.compatible")
												: t("sidebar.plugins.incompatible")}
										</span>
										{integrations.length > 0 && (
											<span className="font-mono text-2xs text-muted-foreground">
												{integrations.join(" · ")}
											</span>
										)}
									</div>

									{entry.distribution === "bundled" && (
										<p className="text-xs leading-4 text-muted-foreground">
											{t("sidebar.plugins.builtInDescription")}
										</p>
									)}
								</InsetPanel>
							);
						}

						if (outcome.status === "rejected") {
							return (
								<Alert
									key={key}
									icon={false}
									tone="destructive"
									className="flex-col gap-2"
								>
									<div className="flex items-start gap-2.5">
										<CircleAlert
											aria-hidden="true"
											className="mt-0.5 size-4 shrink-0 text-destructive"
										/>
										<div className="min-w-0 flex-1">
											<div className="text-sm font-medium text-destructive">
												{outcomeTitle(outcome)}
											</div>
											<div className="mt-0.5 font-mono text-2xs text-muted-foreground">
												{metaText}
											</div>
										</div>
									</div>
									<p className="text-xs leading-4 text-muted-foreground">
										{rejectedReason(outcome)}
									</p>
									{outcome.manifest && (
										<p className="break-all font-mono text-2xs leading-4 text-muted-foreground">
											{outcome.manifest.id} · {outcome.identity.source_id} ·{" "}
											{outcome.identity.candidate_id}
										</p>
									)}
								</Alert>
							);
						}

						return (
							<Alert
								key={key}
								icon={false}
								tone="destructive"
								className="flex-col gap-2"
							>
								<div className="flex items-start gap-2.5">
									<GitCompareArrows
										aria-hidden="true"
										className="mt-0.5 size-4 shrink-0 text-destructive"
									/>
									<div className="min-w-0 flex-1">
										<div className="text-sm font-medium text-destructive">
											{outcomeTitle(outcome)}
										</div>
										<div className="mt-0.5 font-mono text-2xs text-muted-foreground">
											{metaText}
										</div>
									</div>
								</div>
								<p className="text-xs font-medium text-destructive">
									{t("sidebar.plugins.duplicateTitle")}
								</p>
								<p className="text-xs leading-4 text-muted-foreground">
									{t("sidebar.plugins.duplicateFound")}{" "}
									{t("sidebar.plugins.noPackageAutoSelected")}
								</p>
								<div className="flex flex-col gap-0.5">
									{outcome.candidates.map((candidate) => (
										<span
											key={`${candidate.source_id}:${candidate.candidate_id}`}
											className="break-all font-mono text-2xs text-muted-foreground"
										>
											{candidate.source_id} · {candidate.candidate_id} · v
											{candidate.version}
										</span>
									))}
								</div>
							</Alert>
						);
					})}

					{catalog && visible.length === 0 && (
						<EmptyHint>{t("common.noResults")}</EmptyHint>
					)}
				</div>
			)}

			<DurePluginSettingsDialog
				key={`${settingsTarget?.fingerprint ?? "closed"}:${workspaceScopeKey ?? "no-workspace"}`}
				entry={settingsDialogEntry}
				open={settingsDialogEntry !== undefined}
				onOpenChange={(open) => {
					if (!open) setSettingsTarget(null);
				}}
				workspaceScopeKey={workspaceScopeKey}
				workspaceRoot={workspaceRoot}
			/>
		</div>
	);
}
