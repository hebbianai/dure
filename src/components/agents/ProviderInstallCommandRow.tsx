import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { CopyableCommand } from "@/components/common/CopyableCommand";
import { SshFailure } from "@/components/ssh/SshRefusalNotice";
import { Button } from "@/components/ui/button";
import type { ProviderInstallCommand } from "@/lib/agents/providerInstallCommand";
import { Disclosure } from "@/components/ui/disclosure";
import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import { PROVIDERS } from "@/types";

const writeToClipboard = (text: string) => navigator.clipboard.writeText(text);

export interface ProviderSetupFailure {
	cause: unknown;
	guide?: ProviderInstallCommand;
}

export function ProviderInstallGuidance({
	failure,
}: {
	failure: ProviderSetupFailure | null;
}) {
	if (!failure) return null;
	return (
		<div className="space-y-2">
			<SshFailure error={errorMessage(failure.cause)} className="max-w-none">
				<p className="text-meta break-all text-destructive">
					{String(failure.cause)}
				</p>
			</SshFailure>
			{failure.guide && (
				<Disclosure
					size="meta"
					label={t("agents.add.installationGuide")}
					bodyClassName="mt-1.5 space-y-2"
				>
					<p className="text-muted-foreground">
						{t("agents.add.installationGuideHint")}
					</p>
					<ProviderInstallCommandRow entry={failure.guide} />
				</Disclosure>
			)}
		</div>
	);
}

/** The same command can be copied in a retained form or executed by onboarding. */
export function ProviderInstallCommandRow({
	entry,
	onInstall,
}: {
	entry: ProviderInstallCommand;
	onInstall?: (entry: ProviderInstallCommand) => void;
}) {
	const label = (
		<>
			<ProviderGlyph provider={entry.provider} className="size-3.5" />
			<span>{PROVIDERS[entry.provider].label}</span>
		</>
	);
	return (
		<div className="flex w-full min-w-0 items-center gap-1.5">
			{onInstall ? (
				<Button
					type="button"
					variant="outline"
					aria-label={`${PROVIDERS[entry.provider].label} ${t("common.install")}`}
					className="h-8 shrink-0 gap-1.5 rounded-sm px-2.5 text-xs"
					onClick={() => onInstall(entry)}
				>
					{label}
					<span className="text-muted-foreground">{t("common.install")}</span>
				</Button>
			) : (
				<span className="flex shrink-0 items-center gap-1.5 text-xs">
					{label}
				</span>
			)}
			<CopyableCommand
				command={entry.command}
				write={writeToClipboard}
				className="flex-1"
			/>
		</div>
	);
}
