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

export function DefaultProvider() {
	const { availableProviders, defaultProvider, setDefaultProvider } = useAgentLaunchPreferences();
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
		</div>
	);
}

export function LaunchPermissions() {
	const {
		availableProviders,
		skipPermissions,
		permissionsReady,
		providerDefaultsError,
		updating,
		retryPermissions,
		updatePermissions,
	} = useAgentLaunchPreferences();
	const providers = availableProviders.filter((p) => PROVIDERS[p].skipPermFlag);
	const [confirm, setConfirm] = useState<Provider | readonly Provider[]>();
	const bypassed = (Object.keys(skipPermissions) as Provider[]).filter((p) => skipPermissions[p]);
	const disabled = updating || !permissionsReady || (!providers.length && !bypassed.length);
	const label = t("settings.agents.permissions");
	const question = confirm && (
		<InlineConfirmRow
			wholeQuestion
			question={t("agents.permission.bypassHint")}
			confirmLabel={t("agents.chat.permissionSkip")}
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
				<div className="flex flex-wrap gap-2" role="radiogroup" aria-label={label}>
					{[false, true].map((bypass) => (
						<Button
							key={String(bypass)}
							role="radio"
							type="button"
							size="sm"
							aria-checked={
								permissionsReady &&
								(bypass ? providers.length > 0 && providers.every((p) => skipPermissions[p]) : !bypassed.length)
							}
							variant="outline"
							className="aria-checked:bg-glass-tint-selected"
							disabled={disabled}
							onClick={() => {
								setConfirm(bypass ? providers : undefined);
								if (!bypass) updatePermissions([...new Set([...providers, ...bypassed])], false);
							}}
							onKeyDown={(event) => {
								if (!["ArrowRight", "ArrowDown", "ArrowLeft", "ArrowUp"].includes(event.key)) return;
								event.preventDefault();
								const other = event.currentTarget.parentElement?.children[bypass ? 0 : 1] as HTMLButtonElement;
								other.focus();
								other.click();
							}}
						>
							{t(bypass ? "agents.chat.permissionSkip" : "agents.chat.permissionDefault")}
						</Button>
					))}
				</div>
			</div>
			{Array.isArray(confirm) && question}
			<Disclosure label={t("settings.agents.byProvider")} bodyClassName="space-y-2">
				{providers.map((p) => (
					<div key={p}>
						<SettingRow title={t("settings.general.providerSkipPermissions", { label: PROVIDERS[p].label })}>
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
			</Disclosure>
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
