import { LaunchFailureHelp } from "@/components/agents/addAgent/LaunchFailureHelp";
import { Button } from "@/components/ui/button";
import { QuickDispatchFailureText } from "@/components/agents/quickDispatch/QuickDispatchFailureText";
import { providerInstallGuidanceForRun } from "@/lib/agents/providerInstallCommand";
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
	busy,
	onBusyChange,
	onError,
}: {
	state: ReturnType<typeof useWorkNew>;
	cause: unknown;
	busy: boolean;
	onBusyChange(busy: boolean): void;
	onError(cause: unknown): void;
}) {
	const { intents } = useQuickDispatchIntents();
	const host = state.hosts.find((host) => host.id === state.choices.hostId);
	return (
		<div className="space-y-2 px-1 text-meta">
			{cause !== undefined && (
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
				/>
			)}
			{intents
				.filter((intent) => intent.state === "failed")
				.map((intent) => (
					<div key={intent.intentId} className="flex items-center gap-2">
						<span className="min-w-0 flex-1">
							<QuickDispatchFailureText
								text={intent.failure?.message ?? t("common.failed")}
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
