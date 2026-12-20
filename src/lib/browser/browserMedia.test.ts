import { expect, it } from "vitest";
import { browserMediaNotice, parseBrowserMedia } from "./browserMedia";

const page = "https://example.test/watch";
const local = { source: "local" } as const;
const host = { source: "ssh", hostId: "host-a" } as const;

it("shows nothing for an older Host, a page without media or a reading it can't use", () => {
	for (const raw of [
		undefined,
		null,
		"unplayable",
		{},
		{ unplayable: false, sound: false },
		{ unplayable: "yes", sound: 1 },
	])
		expect(
			browserMediaNotice(parseBrowserMedia(raw), page, local),
		).toBeUndefined();
});

it("says a video can't play before it says sound doesn't, and offers the person's browser", () => {
	expect(
		browserMediaNotice(
			parseBrowserMedia({ unplayable: true, sound: true }),
			page,
			local,
		),
	).toEqual({ message: "panels.browser.mediaUnplayable", url: page });
	expect(
		browserMediaNotice(
			parseBrowserMedia({ sound: true, future: 1 }),
			page,
			host,
		),
	).toEqual({ message: "panels.browser.mediaNoSound", url: page });
});

it("hands over only a web address that names the same page on this computer", () => {
	const sound = parseBrowserMedia({ sound: true });
	const address = "http://127.0.0.1:5173/";
	expect(browserMediaNotice(sound, address, local)?.url).toBe(address);
	// A localhost page of a browser on an SSH Host is that Host's, not ours;
	// a pane whose backend isn't known yet hands nothing over.
	for (const backend of [host, undefined])
		expect(browserMediaNotice(sound, address, backend)).toEqual({
			message: "panels.browser.mediaNoSound",
			url: undefined,
		});
	for (const url of [
		undefined,
		"",
		"about:blank",
		"file:///Users/me/video.html",
		"data:text/html,<video>",
		"not a url",
	])
		expect(browserMediaNotice(sound, url, local)).toEqual({
			message: "panels.browser.mediaNoSound",
			url: undefined,
		});
});
