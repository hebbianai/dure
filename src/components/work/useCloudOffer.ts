import { useEffect, useState } from "react";
import { BACKEND_FEATURES, backendSupports } from "@/lib/ipc";
import { allowCloudUse, declineCloudUse } from "@/lib/ipc/dureCloudUse";
import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import { showErrorToast } from "@/lib/toast";
import { askCloudOffer, type CloudOffer } from "@/lib/work/cloudPlace";
import type { StartedNewAgent } from "@/lib/work/newAgentDraft";
import { isMainWindow } from "@/lib/workspace/window/windows";
import type { Provider } from "@/types";

interface CloudOfferQuestion extends CloudOffer {
	provider: Provider;
	/** The person said yes: nothing is asked any more. */
	always: boolean;
	saving: boolean;
	/** Always, or not asked again; both only for the cloud it names. */
	answer(always: boolean): void;
}

/** Asked after a start that stayed here. It goes when the person declines or
 * writes to the agent; a yes stays until then. Only the main window can keep the answer. */
export function useCloudOffer(started: StartedNewAgent): CloudOfferQuestion | undefined {
	const asked = isMainWindow() ? started.cloudOffer : undefined;
	const [open, setOpen] = useState<{ asked: typeof asked; offer: CloudOffer; always?: boolean }>();
	const [saving, setSaving] = useState(false);
	useEffect(() => {
		if (!asked) return;
		let current = true;
		void backendSupports(BACKEND_FEATURES.cloudUseDeclined)
			.then((keeps) => (keeps ? askCloudOffer(asked.body) : undefined))
			.then(
				(offer) => current && setOpen(offer && { asked, offer }),
				() => {},
			);
		return () => {
			current = false;
		};
	}, [asked]);
	if (!asked || open?.asked !== asked) return undefined;
	const { provider } = asked;
	const { offer, always: kept = false } = open;
	return {
		...offer,
		provider,
		always: kept,
		saving,
		answer: async (always) => {
			setSaving(true);
			try {
				await (always ? allowCloudUse : declineCloudUse)(offer.repository, [provider]);
				setOpen((now) => (now?.asked !== asked ? now : always ? { ...now, always } : undefined));
			} catch (error) {
				showErrorToast(t("settings.cloudPush.failed", { error: errorMessage(error) }));
			} finally {
				setSaving(false);
			}
		},
	};
}
