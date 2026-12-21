import { KeepWhole } from "@/components/common/KeepWhole";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { CopyableCommand } from "@/components/common/CopyableCommand";
import { SshFailure } from "@/components/ssh/SshRefusalNotice";
import { Button } from "@/components/ui/button";
import { ProviderPreflightError } from "@/lib/agents/providerPreflight";
import { preflightDisplay } from "@/lib/agents/providerPreflightStatus";
import {
	NODE_NPM_INSTALL_GUIDE,
	type ProviderInstallCommand,
	providerInstallUsesNpm,
} from "@/lib/agents/providerInstallCommand";
import { Disclosure } from "@/components/ui/disclosure";
import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { PROVIDERS } from "@/types";

const writeToClipboard = (text: string) => navigator.clipboard.writeText(text);

export interface ProviderSetupFailure {
	cause: unknown;
	guide?: ProviderInstallCommand;
}

/** `hostName` names the SSH Host a guide installs on; without it, this computer. */
export function ProviderInstallGuidance({
	failure,
	hostName,
	hostId,
	onInstall,
}: {
	failure: ProviderSetupFailure | null;
	hostName?: string;
	hostId?: string;
	onInstall?: (entry: ProviderInstallCommand) => void;
}) {
	if (!failure) return null;
	const preflight =
		failure.cause instanceof ProviderPreflightError
			? preflightDisplay(failure.cause.preflight)
			: null;
	return (
		<div className="space-y-2">
			<SshFailure
				error={errorMessage(failure.cause)}
				hostId={hostId}
				className="max-w-none"
			>
				{preflight?.detail ? (
					<div className="space-y-0.5">
						<p className="text-meta break-words text-destructive">
							{preflight.detail}
						</p>
						{preflight.message && (
							<p
								data-selectable
								className="font-mono text-[11px] break-words text-muted-foreground"
							>
								{preflight.message}
							</p>
						)}
					</div>
				) : (
					<p className="text-meta break-words text-destructive">
						<KeepWhole text={errorMessage(failure.cause)} name={hostName} />
					</p>
				)}
			</SshFailure>
			{failure.guide && (
				<Disclosure
					size="meta"
					label={t("agents.add.installationGuide")}
					bodyClassName="mt-1.5 space-y-2"
				>
					<p className="text-muted-foreground">
						{hostName
							? t("agents.add.installationGuideHintHost", { host: hostName })
							: t("agents.add.installationGuideHint")}
					</p>
					<ProviderInstallList entries={[failure.guide]} onInstall={onInstall} />
				</Disclosure>
			)}
		</div>
	);
}

/** Install rows for missing CLIs, with the Node.js and npm note when one of
 *  them installs through npm. Onboarding, Add Agent and Settings render this.
 *  The rows share one grid, so in a stacked list every command starts at the
 *  same x; a single row reads as before (button, then the command). */
export function ProviderInstallList({
	entries,
	onInstall,
}: {
	entries: readonly ProviderInstallCommand[];
	onInstall?: (entry: ProviderInstallCommand) => void;
}) {
	const npmProviders = entries
		.filter((entry) => providerInstallUsesNpm(entry.provider))
		.map((entry) => PROVIDERS[entry.provider].label);
	return (
		<div className="flex w-full flex-col gap-1" data-selectable>
			<div className="grid w-full grid-cols-[max-content_minmax(0,1fr)] items-center gap-x-1.5 gap-y-1">
				{entries.map((entry) => (
					<ProviderInstallCommandRow
						key={entry.provider}
						entry={entry}
						onInstall={onInstall}
					/>
				))}
			</div>
			{npmProviders.length > 0 && (
				<div className="flex flex-wrap items-center gap-x-2 pt-2 text-xs text-muted-foreground">
					<p>
						{t("onboarding.install.npmRequired", {
							providers: npmProviders.join(", "),
						})}
					</p>
					<Button
						variant="link"
						size="sm"
						className="h-auto px-0 text-xs"
						onClick={() => void openExternalUrl(NODE_NPM_INSTALL_GUIDE)}
					>
						{t("onboarding.install.nodeSetup")}
					</Button>
				</div>
			)}
		</div>
	);
}

/** One row of the list's grid: the command can be copied, or run in a visible
 *  pane with `onInstall`. */
function ProviderInstallCommandRow({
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
		<div className="contents">
			{onInstall ? (
				<Button
					type="button"
					variant="outline"
					aria-label={`${PROVIDERS[entry.provider].label} ${t("common.install")}`}
					className="h-8 justify-start gap-1.5 rounded-sm px-2.5 text-xs"
					onClick={() => onInstall(entry)}
				>
					{label}
					<span className="text-muted-foreground">{t("common.install")}</span>
				</Button>
			) : (
				<span className="flex items-center gap-1.5 text-xs">
					{label}
				</span>
			)}
			<CopyableCommand command={entry.command} write={writeToClipboard} />
		</div>
	);
}
