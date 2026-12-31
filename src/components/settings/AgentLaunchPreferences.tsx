import { useLaunchPermissions } from "./useProviderLaunchDefaultsProjection";
import { commandApprovalHint, supportsSkipPermissions } from "@/lib/agents/providerPermissions";
import { X } from "lucide-react";
import { useState } from "react";
import { Disclosure } from "@/components/ui/disclosure";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { useAgentLaunchPreferences } from "@/components/settings/useAgentLaunchPreferences";
import { SettingRow } from "@/components/settings/SettingsSection";
import { Button } from "@/components/ui/button";
import { ErrorText } from "@/components/ui/error-text";
import { Segmented } from "@/components/ui/segmented";
import { Switch } from "@/components/ui/switch";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { PROVIDERS, type Provider } from "@/types";

/** The same persisted launch preferences in Settings and first-run setup. */
export function AgentLaunchPreferences({ className, disabled = false }: { className?: string; disabled?: boolean }) {
	return (
		<fieldset
			disabled={disabled}
			aria-label={t("common.agent")}
			className={cn("m-0 flex min-w-0 flex-col gap-4 border-0 p-0", className)}
		>
			<DefaultProvider />
			<LaunchPermissions />
		</fieldset>
	);
}

export function DefaultProvider({ showUpgrade = false }: { showUpgrade?: boolean }) {
	const { availableProviders, defaultProvider, setDefaultProvider, moved, dismissUpgrade } = useAgentLaunchPreferences();
	return (
		<div className="flex flex-col gap-2">
			<SettingRow title={t("settings.general.defaultProvider.title")} />
			<Segmented<"auto" | Provider>
				variant="chips"
				value={defaultProvider ?? "auto"}
				onChange={setDefaultProvider}
				options={[
					{ value: "auto", label: t("settings.general.defaultProvider.auto") },
					...availableProviders.map((p) => ({
						value: p,
						label: PROVIDERS[p].label,
						icon: <ProviderGlyph provider={p} className="size-3.5" />,
					})),
				]}
			/>
			{!defaultProvider && (
				<p className="text-sm text-muted-foreground">{t("settings.general.defaultProvider.desc")}</p>
			)}
			{showUpgrade && moved && defaultProvider && PROVIDERS[defaultProvider] && (
				<div className="flex items-center gap-2 text-sm text-muted-foreground">
					<span>{t("settings.general.defaultProvider.moved", { label: PROVIDERS[defaultProvider].label })}</span>
					<Button type="button" size="icon" variant="ghost" aria-label={t("common.close")} onClick={dismissUpgrade}>
						<X className="size-3.5" />
					</Button>
				</div>
			)}
		</div>
	);
}

export function LaunchPermissions() {
	const { supported } = useLaunchPermissions();
	const {
		availableProviders,
		skipPermissions,
		permissionsReady,
		providerDefaultsError,
		updating,
		retryPermissions,
		updatePermissions,
	} = useAgentLaunchPreferences();
	const providers = availableProviders.filter(supportsSkipPermissions);
	const rows = availableProviders.filter((p) => supportsSkipPermissions(p) || commandApprovalHint(p, supported));
	const [confirm, setConfirm] = useState<Provider | readonly Provider[]>();
	const bypassed = (Object.keys(skipPermissions) as Provider[]).filter((p) => supportsSkipPermissions(p) && skipPermissions[p]);
	const disabled = updating || !permissionsReady || (!providers.length && !bypassed.length);
	const label = t("settings.agents.permissions");
	const allBypassed = providers.length > 0 && providers.every((p) => skipPermissions[p]);
	const choice = !bypassed.length ? "rules" : allBypassed ? "skip" : undefined;
	const question = confirm && (
		<InlineConfirmRow
			wholeQuestion
			question={t("agents.permission.bypassHint")}
			confirmLabel={t("agents.permission.bypassConfirm")}
			busy={disabled}
			onCancel={() => setConfirm(undefined)}
			onConfirm={() => {
				updatePermissions(confirm, true);
				setConfirm(undefined);
			}}
		/>
	);
	return (
		<div className="flex flex-col gap-2" data-part="permissions" data-setting={label}>
			<div className="flex flex-wrap items-center justify-between gap-2">
				<span className="text-sm font-medium">{label}</span>
				{(providers.length > 0 || bypassed.length > 0) && <Segmented<"rules" | "skip">
					variant="pills"
					disabled={disabled}
					aria-label={label}
					value={permissionsReady ? choice : undefined}
					options={[
						{ value: "rules", label: t("agents.chat.permissionDefault") },
						{ value: "skip", label: t("agents.chat.permissionSkip") },
					]}
					onChange={(mode) => {
						setConfirm(mode === "skip" ? providers : undefined);
						if (mode === "rules") updatePermissions([...new Set([...providers, ...bypassed])], false);
					}}
				/>}
			</div>
			{Array.isArray(confirm) && question}
			{rows.length > 0 && <Disclosure label={t("settings.agents.byProvider")} bodyClassName="space-y-2">
				{rows.map((p) => !supportsSkipPermissions(p) ? (
					<SettingRow key={p} title={PROVIDERS[p].label} desc={commandApprovalHint(p, supported)} />
				) : (
					<div key={p}>
						<SettingRow
							title={t("settings.general.providerSkipPermissions", { label: PROVIDERS[p].label })}
							desc={skipPermissions[p] ? undefined : commandApprovalHint(p, supported)}
						>
							<Switch
								checked={!!skipPermissions[p]}
								disabled={disabled}
								aria-label={t("settings.general.providerSkipPermissions", { label: PROVIDERS[p].label })}
								onCheckedChange={(value) => (value ? setConfirm(p) : updatePermissions(p, false))}
							/>
						</SettingRow>
						{confirm === p && question}
					</div>
				))}
			</Disclosure>}
			{providerDefaultsError && (
				<div className="flex flex-wrap items-center gap-3 py-2">
					<ErrorText>{t("settings.general.providerDefaults.failed")}</ErrorText>
					<Button type="button" size="sm" variant="outline" disabled={updating} onClick={retryPermissions}>
						{t("common.retry")}
					</Button>
				</div>
			)}
		</div>
	);
}
