import { isWebAddress } from "@/lib/browser/browserAddress";
import { asRecord } from "@/lib/payloadGuards";

/** What a live frame says about its page's media. Hosts older than this
 * reading send none, which shows no notice. */
export interface BrowserMediaObservation {
	readonly unplayable: boolean;
	readonly sound: boolean;
}

export function parseBrowserMedia(
	value: unknown,
): BrowserMediaObservation | undefined {
	const media = asRecord(value);
	if (!media) return undefined;
	return {
		unplayable: media.unplayable === true,
		sound: media.sound === true,
	};
}

/** One quiet line at most. A video that can't play comes first: sound can't
 * help it. The page opens in the person's own browser only from a web
 * address; any other page has nothing to hand over. */
export function browserMediaNotice(
	media: BrowserMediaObservation | undefined,
	url: string | undefined,
) {
	const message = media?.unplayable
		? "panels.browser.mediaUnplayable"
		: media?.sound
			? "panels.browser.mediaNoSound"
			: undefined;
	if (!message) return undefined;
	return { message, url: url && isWebAddress(url) ? url : undefined };
}
