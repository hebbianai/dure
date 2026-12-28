import { Cloud } from "lucide-react";
import { ChatSystemRow } from "@/components/agents/chat/ChatSystemRow";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import { cloudProvider } from "@/lib/work/cloudPlace";
import type { StartedNewAgent } from "@/lib/work/newAgentDraft";
import { UncutText } from "./UncutText";
import { useCloudOffer } from "./useCloudOffer";

/** The question whether a repository's tasks may use the cloud from now on, and
 * after a yes what that changes. Its checks take a while, so it stands apart
 * from the line about the start. */
export function WorkCloudOffer({ started }: { started: StartedNewAgent }) {
	const offer = useCloudOffer(started);
	if (!offer) return null;
	const { repository, also, provider, always, saving, answer } = offer;
	const adapter = cloudProvider(provider);
	const cloud = adapter?.calledIn?.() ?? adapter?.name ?? provider;
	const copy = always ? "work.place.offerKept" : also ? "work.place.offerAlso" : "work.place.offer";
	return (
		<div className="px-4 pb-2">
			<ChatSystemRow
				icon={Cloud}
				attention={!always}
				disclosureKey={`cloud-offer:${started.requestId}`}
				wraps
				line={
					<span className="min-w-0 break-words">
						<span role="status">
							<UncutText text={t(copy, { repository, cloud })} whole={[repository]} />
						</span>
						{!always && (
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
						)}
					</span>
				}
			/>
		</div>
	);
}
