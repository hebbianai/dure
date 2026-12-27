import { Fragment } from "react";
import { useBackendRecoverySummary } from "@/components/settings/useBackendRecoverySummary";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { cn } from "@/lib/utils";
import { PROVIDERS, type Provider } from "@/types";

/** Quiet one-line automatic account recovery summary for a server row in
 * Settings → Servers, linking directly to that server in Settings → Accounts. */
export function BackendRecoverySummary({
	backend,
	onOpenAccounts,
}: {
	backend: BackendStatus;
	onOpenAccounts?: (backendId: string, provider?: Provider) => void;
}) {
	const readable =
		backend.kind !== "unreachable" &&
		backend.kind !== "waiting" &&
		backend.kind !== "gone" &&
		backend.kind !== "replaced" &&
		backend.kind !== "notPinned";
	const { items, priorityProvider } = useBackendRecoverySummary(
		backend.profileId,
		readable,
	);
	if (!readable || items.length === 0) return null;
	const open = () => {
		if (onOpenAccounts) {
			onOpenAccounts(backend.profileId, priorityProvider);
		} else {
			openSettingsPage("accounts", {
				server: backend.profileId,
				provider: priorityProvider,
			});
		}
	};
	return (
		<div
			data-backend-recovery-summary={backend.profileId}
			className="flex items-start justify-between gap-3"
		>
			<p className="flex min-w-0 flex-col gap-0.5 text-xs text-muted-foreground">
				<span className="text-foreground">
					{t("settings.backends.recovery.title")}
				</span>
				<span className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5">
					{items.map((item, index) => (
						<Fragment key={item.provider}>
							{index > 0 && <span aria-hidden>·</span>}
							<span
								data-provider={item.provider}
								data-unprotected={item.unprotected ? "true" : undefined}
								className={cn(item.unprotected && "font-medium text-status-warn")}
							>
								{item.enabled && item.allowedCount > 0
									? t("settings.backends.recovery.providerOn", {
											provider: PROVIDERS[item.provider].label,
											count: item.allowedCount,
										})
									: item.liveAgentCount > 0
										? t("settings.backends.recovery.providerOffRunning", {
												provider: PROVIDERS[item.provider].label,
												count: item.liveAgentCount,
											})
										: t("settings.backends.recovery.providerOff", {
												provider: PROVIDERS[item.provider].label,
											})}
							</span>
						</Fragment>
					))}
				</span>
			</p>
			<Button size="xs" variant="ghost" className="shrink-0" onClick={open}>
				{t("settings.backends.recovery.configure")}
			</Button>
		</div>
	);
}
