import { afterEach, describe, expect, it } from "vitest";
import { setLang, t } from "@/lib/i18n";
import { conversationContinuationName } from "./conversationContinuationName";

describe("conversationContinuationName", () => {
	afterEach(() => setLang("ko"));

	it("names the continuing Agent by its title", () => {
		setLang("en");
		expect(
			conversationContinuationName("Fix the auth refresh", "auth-refresh-2"),
		).toBe("auth-refresh-2");
	});

	it("says another Agent with the same name when the titles match", () => {
		setLang("en");
		expect(
			conversationContinuationName("Fix the auth refresh", "Fix the auth refresh"),
		).toBe(t("terminal.recovery.sameNameAgent"));
	});
});
