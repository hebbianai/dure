import { FailureLine } from "@/components/common/FailureLine";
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
import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { PROVIDERS } from "@/types";

const writeToClipboard = (text: string) => navigator.clipboard.writeText(text);

export interface ProviderSetupFailure {
	cause: unknown;
	guide?: ProviderInstallCommand;
	details?: string;
}

const missingText = ({ provider }: ProviderInstallCommand, server?: string) =>
	server
		? t("agents.install.missingOn", { provider: PROVIDERS[provider].label, server })
		: t("agents.install.missingHere", { provider: PROVIDERS[provider].label });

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
	const { guide, details } = failure;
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
				{guide && details ? (
					<FailureLine text={<KeepWhole text={missingText(guide, hostName)} name={hostName} />} details={details} />
				) : !guide && preflight?.detail ? (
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
						<KeepWhole text={guide ? missingText(guide, hostName) : errorMessage(failure.cause)} name={hostName} />
					</p>
				)}
			</SshFailure>
			{guide && <ProviderInstallList entries={[guide]} onInstall={onInstall} />}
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
	const { label } = PROVIDERS[entry.provider];
	const glyph = <ProviderGlyph provider={entry.provider} className="size-3.5" />;
	return (
		<div className="contents">
			{onInstall ? (
				<Button
					type="button"
					variant="outline"
					className="h-8 justify-start gap-1.5 rounded-sm px-2.5 text-xs"
					onClick={() => onInstall(entry)}
				>
					{glyph}
					{t("agents.install.action", { provider: label })}
				</Button>
			) : (
				<span className="flex items-center gap-1.5 text-xs">
					{glyph}
					{label}
				</span>
			)}
			<CopyableCommand command={entry.command} write={writeToClipboard} />
		</div>
	);
}
