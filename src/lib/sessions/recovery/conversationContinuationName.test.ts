import { afterEach, describe, expect, it } from "vitest";
import { setLang, t } from "@/lib/i18n";
import { agentFixture } from "@/test/agentFixtures";
import { conversationContinuationName } from "./conversationContinuationName";

describe("conversationContinuationName", () => {
	afterEach(() => setLang("ko"));

	it("names the continuing Agent by its title", () => {
		setLang("en");
		expect(
			conversationContinuationName(
				agentFixture({ name: "auth-refresh", displayName: "Fix the auth refresh" }),
				agentFixture({ id: "agent-2", name: "auth-refresh-2" }),
			),
		).toBe("auth-refresh-2");
	});

	it("says another Agent with the same name when the titles match", () => {
		setLang("en");
		const sameName = t("terminal.recovery.sameNameAgent");
		// dure runs resume --conversation under the ended Agent's --name.
		expect(
			conversationContinuationName(
				agentFixture({ name: "auth-refresh" }),
				agentFixture({ id: "agent-2", name: "auth-refresh" }),
			),
		).toBe(sameName);
		// Two handles under one title: the title is what the list shows.
		expect(
			conversationContinuationName(
				agentFixture({ name: "auth-refresh", displayName: "Fix the auth refresh" }),
				agentFixture({ id: "agent-2", name: "other", displayName: "Fix the auth refresh" }),
			),
		).toBe(sameName);
	});
});
