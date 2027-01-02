import { useEffect, useRef } from "react";
import { ProviderInstallGuidance } from "@/components/agents/ProviderInstallCommandRow";
import { FailureLine } from "@/components/common/FailureLine";
import { CloudTaskQuestion } from "@/lib/work/startPlace";
import { Button } from "@/components/ui/button";
import { QuickDispatchFailureText } from "@/components/agents/quickDispatch/QuickDispatchFailureText";
import { useWorkProviderInstall } from "@/components/work/useWorkProviderInstall";
import {
	type ProviderInstallCommand,
	providerInstallGuidanceForRun,
} from "@/lib/agents/providerInstallCommand";
import { serverSignInRefusalKey } from "@/lib/agents/serverSignIn";
import { retryWorkTerminal } from "@/lib/work/startWorkNewTerminal";
import {
	canRetryQuickDispatchFailure,
	completeQuickDispatchIntent,
	waitingForServerSignIn,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";
import type { useWorkNewTerminal } from "./useWorkNewTerminal";
import { DureAgentRunError } from "@/lib/ipc/dureAgentRun";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { launchAccountName } from "@/lib/work/launchAccountNotice";
import { t } from "@/lib/i18n";
import type { useWorkNew } from "./useWorkNew";

const missingOn = (provider: string, hostId = "") => `${provider}@${hostId}`;

/** Existing install/login help and unfinished starts remain reachable in New. */
export function WorkNewRecovery({
	terminal,
	state,
	cause,
	failure,
	onAnswer,
	disabled,
	onStartOn,
	onInstalled,
}: {
	terminal: ReturnType<typeof useWorkNewTerminal>;
	state: ReturnType<typeof useWorkNew>;
	cause: unknown;
	/** The failed start in words, with its codes for a report. */
	failure?: { text: string; details: string };
	onAnswer?(answer: "here" | "cloud"): void;
	disabled?: boolean;
	onStartOn?(account: string): void;
	/** The missing CLI's installer finished, so the start can be sent again. */
	onInstalled(): void;
}) {
	const other = cause instanceof DureAgentRunError && cause.details?.errorCode === "cloud_start_refused"
		? cause.details.alternative : undefined;
	const runInstall = useWorkProviderInstall(state.activeSpaceId);
	const { intents, waiting } = terminal;
	const host = state.hosts.find((host) => host.id === state.choices.hostId);
	const guide = providerInstallGuidanceForRun(cause, {
		provider: state.choices.provider,
		source: host ? "ssh" : "local",
	});
	// A start tried again meanwhile can have failed for another reason.
	const missing = useRef<string>(undefined);
	useEffect(() => {
		missing.current = guide && missingOn(guide.provider, host?.id);
	});
	const install = (entry: ProviderInstallCommand) => {
		runInstall(entry, {
			host,
			onComplete: () => {
				if (missing.current === missingOn(entry.provider, host?.id)) onInstalled();
			},
		});
	};
	return (
		<div className="space-y-2 px-1 text-meta">
			{cause instanceof CloudTaskQuestion ? onAnswer && (
				<div className="space-y-1.5 pb-2">
					<p role="status" className="text-status-warn [overflow-wrap:anywhere]">{cause.message}</p>
					<div className="flex flex-wrap gap-2">
						<Button type="button" size="xs" variant="outline" disabled={disabled} onClick={() => onAnswer("here")}>
							{t("work.cloud.startHere")}
						</Button>
						<Button type="button" size="xs" variant="ghost" disabled={disabled} onClick={() => onAnswer("cloud")}>
							{t("work.cloud.sendAnyway")}
						</Button>
					</div>
				</div>
			) : failure && !guide ? (
				<div role="status" className="pb-2 whitespace-pre-wrap [overflow-wrap:anywhere]">
					<FailureLine text={<QuickDispatchFailureText text={failure.text} />} details={failure.details} />
					{onStartOn && isDureDomainIdV1(other) && (
						<Button
							type="button"
							size="xs"
							variant="outline"
							className="mt-1.5 h-auto min-h-6 max-w-full whitespace-normal text-left"
							onClick={() => onStartOn(other)}
						>
							{t("work.cloud.startOn", { account: launchAccountName(other, "codex", state.accounts) ?? other })}
						</Button>
					)}
				</div>
			) : (
				cause !== undefined && (
					<div className="pb-2">
						<ProviderInstallGuidance
							failure={{ cause, guide, details: failure?.details }}
							hostName={host?.name}
							hostId={host?.id}
							onInstall={install}
						/>
					</div>
				)
			)}
			{intents
				.filter(
					(intent) =>
						intent.state === "failed" &&
						(!intent.remoteTarget ||
							intent.remoteTarget.hostId === host?.id ||
							(!host && !waitingForServerSignIn(intent))),
				)
				.map((intent) => {
					const signIn = waitingForServerSignIn(intent);
					const key = signIn && serverSignInRefusalKey(intent.failure?.code);
					const account = key && state.accounts.find((one) => one.id === intent.accountId);
					const message = key && account && host
						? t(key, { account: account.name, host: host.name })
						: intent.failure?.message ?? t("common.failed");
					return (
						<div key={intent.intentId} className="flex items-center gap-2">
							<span className="min-w-0 flex-1">
								<FailureLine
									text={
										<QuickDispatchFailureText
											text={signIn ? `${message} ${t("work.new.serverSignInRetry")}` : message}
										/>
									}
									details={intent.failure?.code ?? intent.intentId}
								/>
							</span>
							{canRetryQuickDispatchFailure(intent.failure) && (
								<Button
									size="xs"
									variant="ghost"
									disabled={signIn && (intent !== waiting || terminal.disabled)}
									onClick={signIn ? terminal.start : () => void retryWorkTerminal(intent.intentId)}
								>
									{t("common.retry")}
								</Button>
							)}
							<Button
								size="xs"
								variant="ghost"
								onClick={() => void completeQuickDispatchIntent(intent.intentId, undefined, intent)}
							>
								{t("common.close")}
							</Button>
						</div>
					);
				})}
		</div>
	);
}
