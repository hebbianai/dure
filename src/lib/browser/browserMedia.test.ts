import { expect, it } from "vitest";
import { browserMediaNotice, parseBrowserMedia } from "./browserMedia";

it("keeps older and future Hosts usable without inventing a media failure", () => {
	for (const raw of [
		undefined,
		null,
		{},
		{ failures: null },
		{ failures: [] },
		{ failures: ["network", 4] },
	]) {
		expect(browserMediaNotice(parseBrowserMedia(raw))).toBeUndefined();
	}
});

it("shows one notice for several failed videos and clears it on recovery", () => {
	expect(
		browserMediaNotice(
			parseBrowserMedia({ failures: ["decode", "unsupported", "unsupported"] }),
		),
	).toBe("panels.browser.mediaUnsupported");
	expect(browserMediaNotice(parseBrowserMedia({ failures: ["decode"] }))).toBe(
		"panels.browser.mediaDecodeFailed",
	);
	expect(
		browserMediaNotice(parseBrowserMedia({ failures: [] })),
	).toBeUndefined();
});
