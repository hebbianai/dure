import { describe, expect, it } from "vitest";
import {
	agentDisplayState,
	composerNoticeKey,
	draftWarnings,
	notDeliveredKey,
} from "@/lib/team/teamNotices";
import type { TeamPrincipal } from "@/lib/team/teamModel";
import { en } from "@/locales/en";

const directory: Record<string, TeamPrincipal> = {
	mina: { kind: "person", id: "mina", name: "Mina", handle: "mina" },
	ray: { kind: "person", id: "ray", name: "Ray", handle: "ray" },
	theo: { kind: "agent", id: "theo", name: "Theo", handle: "theo", owner: "mina", mentionableBy: "owner" },
	quiet: { kind: "agent", id: "quiet", name: "Quiet", handle: "quiet", owner: "mina", mentionableBy: "nobody" },
	away: { kind: "agent", id: "away", name: "Away", handle: "away", owner: "ray", state: "offline" },
};

describe("notice tables", () => {
	it("says every known reason in its own words and an unknown one plainly", () => {
		for (const reason of [
			"agent.incoming",
			"agent.queued",
			"conversation.agent_run",
			"member.mentions",
			"agent.posts",
			"delivery.refused",
			"delivery.expired",
		]) {
			expect(notDeliveredKey(reason)).not.toBe("team.notDelivered.other");
			expect(en[notDeliveredKey(reason)], reason).toBeTruthy();
		}
		expect(notDeliveredKey("agent.someday")).toBe("team.notDelivered.other");
		expect(composerNoticeKey("brand_new")).toBe("team.composer.notice.notPosted");
		expect(en[composerNoticeKey("member.mentions")]).toBeTruthy();
	});

	it("warns before sending a mention an agent will not take", () => {
		expect(
			draftWarnings({ directory, viewer: "ray" }, ["theo", "quiet", "away", "mina"]),
		).toEqual([
			{ agent: "theo", key: "team.composer.warning.ownerOnly" },
			{ agent: "quiet", key: "team.composer.warning.noMentions" },
			{ agent: "away", key: "team.composer.warning.offline" },
		]);
		expect(draftWarnings({ directory, viewer: "mina" }, ["theo", "quiet"])).toEqual([]);
	});

	it("draws a live state with the one status mark", () => {
		expect(agentDisplayState("needs_owner")).toBe("blocked");
		expect(agentDisplayState(undefined)).toBe("unknown");
	});
});
