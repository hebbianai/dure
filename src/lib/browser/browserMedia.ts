import { asRecord } from "@/lib/payloadGuards";

const notices = {
	unsupported: "panels.browser.mediaUnsupported",
	decode: "panels.browser.mediaDecodeFailed",
} as const;

export interface BrowserMediaObservation {
	readonly failures: readonly (keyof typeof notices)[];
}

/** Optional frame metadata: older Hosts omit it; unknown future failures do
 * not invalidate a usable image or claim a decoding problem we cannot name. */
export function parseBrowserMedia(
	value: unknown,
): BrowserMediaObservation | undefined {
	const media = asRecord(value);
	if (!Array.isArray(media?.failures)) return undefined;
	const failures = media.failures;
	return {
		failures: Object.keys(notices).filter(
			(failure): failure is keyof typeof notices =>
				failures.includes(failure),
		),
	};
}

export function browserMediaNotice(media: BrowserMediaObservation | undefined) {
	const failure = media?.failures[0];
	return failure ? notices[failure] : undefined;
}
