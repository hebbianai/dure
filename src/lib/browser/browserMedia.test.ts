import { expect, it } from "vitest";
import { browserMediaNotice, parseBrowserMedia } from "./browserMedia";

const page = "https://example.test/watch";

it("shows nothing for an older Host, a page without media or a reading it can't use", () => {
	for (const raw of [
		undefined,
		null,
		"unplayable",
		{},
		{ unplayable: false, sound: false },
		{ unplayable: "yes", sound: 1 },
	])
		expect(browserMediaNotice(parseBrowserMedia(raw), page)).toBeUndefined();
});

it("says a video can't play before it says sound doesn't, and offers the person's browser", () => {
	expect(
		browserMediaNotice(
			parseBrowserMedia({ unplayable: true, sound: true }),
			page,
		),
	).toEqual({ message: "panels.browser.mediaUnplayable", url: page });
	expect(
		browserMediaNotice(parseBrowserMedia({ sound: true, future: 1 }), page),
	).toEqual({ message: "panels.browser.mediaNoSound", url: page });
});

it("hands only a web address to the person's browser", () => {
	const sound = parseBrowserMedia({ sound: true });
	expect(browserMediaNotice(sound, "http://127.0.0.1:5173/")?.url).toBe(
		"http://127.0.0.1:5173/",
	);
	for (const url of [
		undefined,
		"",
		"about:blank",
		"file:///Users/me/video.html",
		"data:text/html,<video>",
		"not a url",
	])
		expect(browserMediaNotice(sound, url)).toEqual({
			message: "panels.browser.mediaNoSound",
			url: undefined,
		});
});
