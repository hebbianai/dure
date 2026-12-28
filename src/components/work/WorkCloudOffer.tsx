import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import { cloudProvider } from "@/lib/work/cloudPlace";
import type { StartedNewAgent } from "@/lib/work/newAgentDraft";
import { UncutText } from "./UncutText";
import { useCloudOffer } from "./useCloudOffer";

/** The question whether a repository's tasks may use the cloud from now on. Its
 * checks take a while, so it stands apart from the line about the start. */
export function WorkCloudOffer({ started }: { started: StartedNewAgent }) {
	const offer = useCloudOffer(started);
	if (!offer) return null;
	const { repository, also, provider, saving, answer } = offer;
	const adapter = cloudProvider(provider);
	const cloud = adapter?.calledIn?.() ?? adapter?.name ?? provider;
	return (
		<div className="px-4 pb-2 text-meta text-muted-foreground [overflow-wrap:anywhere]">
			<span role="status">
				<UncutText
					text={t(also ? "work.place.offerAlso" : "work.place.offer", { repository, cloud })}
					whole={[repository]}
				/>
			</span>
			<span className="mt-1.5 flex flex-wrap items-center gap-1.5">
				<Button type="button" size="xs" variant="outline" wrap className={CHAT_QUIET_ACTION} disabled={saving} onClick={() => answer(true)}>
					<span>
						<UncutText text={t("work.place.always", { repository })} whole={[repository]} />
					</span>
				</Button>
				<Button type="button" size="xs" variant="outline" wrap className={CHAT_QUIET_ACTION} disabled={saving} onClick={() => answer(false)}>
					{t("work.place.offerDismiss")}
				</Button>
			</span>
		</div>
	);
}
