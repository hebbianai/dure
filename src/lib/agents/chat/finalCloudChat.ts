// A cloud Chat that ended and that nothing can start again: which one it is,
// and what Dure says of it.
import { canResumeCloud } from "../../../../cli/lib/contracts/agent-spawn-worktree.mjs";
import { t } from "@/lib/i18n";
import { PROVIDERS, type Provider } from "@/types";

/** A cloud Chat starts again only on its own thread, with a provider whose
 * cloud can continue one. */
export function resumableCloudThread(provider: string, hasThread: boolean): boolean {
	return hasThread && canResumeCloud(provider);
}

/** `page` is a cloud Chat that nothing can start again. */
export function cloudChatIsFinal(
	page:
		| {
				readonly place?: { readonly kind: string };
				readonly binding: {
					readonly providerId: string;
					readonly providerConversationRef: string | null;
				};
		  }
		| null
		| undefined,
): boolean {
	return (
		page?.place?.kind === "cloud" &&
		!resumableCloudThread(page.binding.providerId, !!page.binding.providerConversationRef)
	);
}

/** Why, and the way on. Where the provider's cloud can continue a thread, the
 * missing one is the cause. */
export function finalCloudChatText(provider: string): string {
	return canResumeCloud(provider)
		? t("agents.restart.cloudNoThread")
		: t("agents.restart.cloudProvider", {
				provider: PROVIDERS[provider as Provider]?.label ?? provider,
			});
}
