import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import {
	agentDisplayState,
	noticeKey,
	noticeSaysDone,
	noticeText,
	settle,
	draftWarnings,
	notDeliveredKey,
} from "@/lib/team/teamNotices";
import type { TeamPrincipal } from "@/lib/team/teamModel";
import { en } from "@/locales/en";

const directory = new Map<string, TeamPrincipal>(
	(
		[
			{ kind: "person", id: "mina", name: "Mina", handle: "mina" },
			{ kind: "person", id: "ray", name: "Ray", handle: "ray" },
			{ kind: "agent", id: "theo", name: "Theo", handle: "theo", owner: "mina", mentionableBy: "owner" },
			{ kind: "agent", id: "quiet", name: "Quiet", handle: "quiet", owner: "mina", mentionableBy: "nobody" },
			{ kind: "agent", id: "away", name: "Away", handle: "away", owner: "ray", state: "offline" },
		] satisfies TeamPrincipal[]
	).map((each) => [each.id, each]),
);

describe("notice tables", () => {
	it("says every known reason in its own words and an unknown one plainly", () => {
		for (const reason of [
			"agent.incoming",
			"agent.queued",
			"agent.step",
			"agent.approval",
			"agent.question",
			"conversation.agent_run",
			"member.mentions",
			"agent.posts",
			"delivery.refused",
			"delivery.expired",
			"delivery.unconfirmed",
			"delivery.person_prompt",
			"delivery.agent_exited",
			"delivery.write_failed",
			"delivery.limit_menu",
		]) {
			expect(notDeliveredKey(reason)).not.toBe("team.notDelivered.other");
			expect(en[notDeliveredKey(reason)], reason).toBeTruthy();
		}
		expect(en["team.notDelivered.limitMenuWithReset"]).toBeTruthy();
		expect(notDeliveredKey("agent.someday")).toBe("team.notDelivered.other");
		expect(noticeKey("brand_new")).toBe("team.notice.notDone");
		// A name the host refused for what does not show, or its length.
		expect(noticeKey("invalid_name.invisible_character")).toBe("team.notice.nameInvisible");
		expect(en[noticeKey("invalid_name.invisible_character")]).toBeTruthy();
		expect(noticeKey("invalid_name.too_long")).toBe("team.notice.nameLong");
		// Only what says it is already so reads as done.
		expect(noticeSaysDone("already_taken_down")).toBe(true);
		expect(en[noticeKey("already_taken_down")]).toBeTruthy();
		expect(noticeSaysDone("not_signed")).toBe(false);
		expect(noticeSaysDone("constructor")).toBe(false);
		expect(en[noticeKey("member.mentions")]).toBeTruthy();
		for (const name of ["constructor", "toString", "__proto__"]) {
			expect(notDeliveredKey(name)).toBe("team.notDelivered.other");
			expect(noticeKey(name)).toBe("team.notice.notDone");
		}
	});

	it("names this computer only for a request to its own backend", () => {
		expect(noticeKey("unavailable", "local")).toBe("team.notice.localUnavailable");
		expect(noticeKey("unavailable", "ssh-office")).toBe("team.notice.unavailable");
		expect(noticeKey("unavailable")).toBe("team.notice.unavailable");
	});

	it("names the server, not this computer, for what a server could not do", () => {
		for (const reason of ["hosting.server_storage", "hosting.server_update"]) {
			expect(noticeKey(reason)).not.toBe("team.notice.notDone");
			expect(en[noticeKey(reason)], reason).toMatch(/\bserver\b/);
		}
	});

	it("reports hosting.personal_off without pointing to a retired switch and drops personal_switch_off", () => {
		expect(noticeKey("hosting.personal_off")).toBe("team.notice.personalOffNoSwitch");
		expect(noticeText({ reason: "hosting.personal_off" })).toBe(t("team.notice.personalOffNoSwitch"));
		expect(noticeKey("hosting.personal_switch_off")).toBe("team.notice.notDone");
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

describe("settle", () => {
	it("reads a source that threw as a host it could not reach", async () => {
		const unreachable = { taken: false, notice: { reason: "unavailable" } };
		await expect(settle(() => Promise.reject(new Error("offline")))).resolves.toEqual(unreachable);
		await expect(
			settle(() => {
				throw new Error("thrown before any promise");
			}),
		).resolves.toEqual(unreachable);
		await expect(settle(() => Promise.resolve({ taken: true as const }))).resolves.toEqual({
			taken: true,
		});
	});
});
