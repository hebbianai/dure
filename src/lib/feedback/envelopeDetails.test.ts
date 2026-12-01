import { beforeEach, describe, expect, it } from "vitest";
import { envelopeEnvironmentRows } from "@/lib/feedback/envelopeDetails";
import { setLang } from "@/lib/i18n";

beforeEach(() => {
	setLang("en");
});

describe("envelopeEnvironmentRows", () => {
	it("lists the six environment values under the shared labels", () => {
		expect(
			envelopeEnvironmentRows({
				app: "b-123",
				channel: "stable",
				os: "macOS 14.5",
				arch: "arm64",
				locale: "en",
				window: "1280x800",
			}),
		).toEqual([
			{ label: "OS", value: "macOS 14.5" },
			{ label: "Architecture", value: "arm64" },
			{ label: "Language", value: "en" },
			{ label: "Window", value: "1280x800" },
			{ label: "App build", value: "b-123" },
			{ label: "Channel", value: "stable" },
		]);
	});
});
