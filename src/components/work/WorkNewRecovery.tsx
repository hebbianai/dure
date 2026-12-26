import { useContext } from "react";
import { LaunchFailureHelp } from "@/components/agents/addAgent/LaunchFailureHelp";
import { FailureLine } from "@/components/common/FailureLine";
import { Button } from "@/components/ui/button";
import { QuickDispatchFailureText } from "@/components/agents/quickDispatch/QuickDispatchFailureText";
import { WorkSignInPlace } from "@/components/work/useWorkSignIn";
import { refreshInstalledProviders } from "@/lib/agents/agentInstalls";
import { providerInstallGuidanceForRun } from "@/lib/agents/providerInstallCommand";
import { providerInstallBeside } from "@/lib/agents/providerInstallPane";
import { retryQuickDispatch } from "@/lib/agents/quickDispatch/quickDispatchRun";
import {
	canRetryQuickDispatchFailure,
	completeQuickDispatchIntent,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";
import { useQuickDispatchIntents } from "@/lib/agents/quickDispatch/useQuickDispatchIntents";
import { t } from "@/lib/i18n";
import type { useWorkNew } from "./useWorkNew";

/** Existing install/login help and unfinished starts remain reachable in New. */
export function WorkNewRecovery({
	state,
	cause,
	failure,
	busy,
	onBusyChange,
	onError,
	onInstalled,
}: {
	state: ReturnType<typeof useWorkNew>;
	cause: unknown;
	/** The failed step of the last start, in words, with its code for a report.
	 *  It needs none of the help a `cause` can get. */
	failure?: { text: string; details: string };
	busy: boolean;
	onBusyChange(busy: boolean): void;
	onError(cause: unknown): void;
	/** The missing CLI is there now, so the start can be tried again. */
	onInstalled(): void;
}) {
	const place = useContext(WorkSignInPlace);
	const { intents } = useQuickDispatchIntents();
	const host = state.hosts.find((host) => host.id === state.choices.hostId);
	return (
		<div className="space-y-2 px-1 text-meta">
			{failure ? (
				<div role="status" className="pb-2">
					<FailureLine
						text={<QuickDispatchFailureText text={failure.text} />}
						details={failure.details}
					/>
				</div>
			) : cause !== undefined && (
				<LaunchFailureHelp
					failure={{
						cause,
						guide: providerInstallGuidanceForRun(cause, {
							provider: state.choices.provider,
							source: host ? "ssh" : "local",
						}),
					}}
					hostLaunch={
						host
							? {
									host,
									provider: state.choices.provider,
									cwd: state.project?.path ?? state.choices.folderPath ?? "",
									desktopId: state.activeSpaceId,
								}
							: null
					}
					agentRegistered
					busy={busy}
					desktopId={state.activeSpaceId}
					onBusyChange={onBusyChange}
					onError={onError}
					onClose={() => {}}
					onInstall={place ? (entry) => void place({
						...providerInstallBeside(entry, host),
						// On this computer it ends by itself, so it may finish out of sight.
						finishesAlone: !host,
						onSignedIn: () => {
							if (!host) void refreshInstalledProviders();
							onInstalled();
						},
					}) : undefined}
				/>
			)}
			{intents
				.filter((intent) => intent.state === "failed")
				.map((intent) => (
					<div key={intent.intentId} className="flex items-center gap-2">
						<span className="min-w-0 flex-1">
							<FailureLine
								text={<QuickDispatchFailureText text={intent.failure?.message ?? t("common.failed")} />}
								details={intent.failure?.code ?? intent.intentId}
							/>
						</span>
						{canRetryQuickDispatchFailure(intent.failure) && (
							<Button
								size="xs"
								variant="ghost"
								onClick={() => void retryQuickDispatch(intent.intentId)}
							>
								{t("common.retry")}
							</Button>
						)}
						<Button
							size="xs"
							variant="ghost"
							onClick={() => void completeQuickDispatchIntent(intent.intentId)}
						>
							{t("common.close")}
						</Button>
					</div>
				))}
		</div>
	);
}
