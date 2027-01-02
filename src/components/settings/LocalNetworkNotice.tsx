import { CornerNotice } from "@/components/common/CornerNotice";
import { FLOATING_CARD } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import type { LocalNetworkNoticeState } from "@/lib/settings/useLocalNetworkNotice";

function LocalNetworkNoticeCard({
	notice,
}: {
	notice: LocalNetworkNoticeState;
}) {
	return (
		<CornerNotice>
			<section
				aria-labelledby="local-network-notice-title"
				data-slot="local-network-notice"
				className={`pointer-events-auto p-4 text-foreground ${FLOATING_CARD}`}
			>
				<h2 id="local-network-notice-title" className="text-base font-semibold">
					{t("settings.macosPerms.localNetworkNotice.title")}
				</h2>
				{notice.step === "ask" ? (
					<>
						<p className="mt-3 text-sm text-muted-foreground">
							{notice.reshown
								? t("settings.macosPerms.localNetworkNotice.reshownBody")
								: t("settings.macosPerms.localNetworkNotice.body")}
						</p>
						{notice.failed ? (
							<p role="alert" className="mt-2 text-xs text-destructive">
								{t("settings.macosPerms.localNetworkNotice.failed")}
							</p>
						) : null}
						<div className="mt-4 flex flex-wrap items-center gap-2">
							<Button
								type="button"
								size="sm"
								disabled={notice.busy}
								onClick={notice.onContinue}
							>
								{notice.busy
									? t("settings.macosPerms.localNetworkNotice.checking")
									: t("settings.macosPerms.localNetworkNotice.continue")}
							</Button>
							<Button
								type="button"
								size="sm"
								variant="outline"
								onClick={notice.onNotNow}
							>
								{t("settings.macosPerms.localNetworkNotice.notNow")}
							</Button>
						</div>
					</>
				) : (
					<>
						<p role="status" className="mt-3 text-sm text-muted-foreground">
							{t("settings.macosPerms.localNetworkNotice.openSettingsNote")}
						</p>
						<div className="mt-4 flex flex-wrap items-center gap-2">
							<Button
								type="button"
								size="sm"
								onClick={notice.onOpenSettings}
							>
								{t("common.openSettings")}
							</Button>
							<Button
								type="button"
								size="sm"
								variant="outline"
								onClick={notice.onClose}
							>
								{t("common.close")}
							</Button>
						</div>
					</>
				)}
			</section>
		</CornerNotice>
	);
}

export function LocalNetworkNotice({
	notice,
	hidden = false,
}: {
	notice: LocalNetworkNoticeState | null;
	hidden?: boolean;
}) {
	if (hidden || !notice) return null;
	return <LocalNetworkNoticeCard notice={notice} />;
}
