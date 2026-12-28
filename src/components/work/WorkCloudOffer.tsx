import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import { cloudProvider } from "@/lib/work/cloudPlace";
import { UncutText } from "./UncutText";
import type { CloudOfferQuestion } from "./useCloudOffer";

/** The question whether a repository's tasks may use the cloud from now on. */
export function WorkCloudOffer({ offer: { repository, also, provider, saving, answer } }: { offer: CloudOfferQuestion }) {
	const adapter = cloudProvider(provider);
	const cloud = adapter?.calledIn?.() ?? adapter?.name ?? provider;
	return (
		<div className="mt-1">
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
