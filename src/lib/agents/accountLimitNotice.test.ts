import { beforeEach, expect, it } from "vitest";
import { setLang } from "@/lib/i18n";
import type { LimitMove } from "@/lib/ipc/dureAccountRecovery";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { moveMessage } from "./accountLimitNotice";

const offer: LimitMove = {
	id: "a".repeat(32), profileId: "local", target: "Home",
	authority: testDureBackendRouteAuthority("local", "generation"),
	limit: { count: 3, account: "Work", window: "weekly" },
};

beforeEach(() => setLang("en"));

it("does not claim a pending switch failed or that all skipped agents were busy", () => {
	expect(moveMessage({ offer, outcome: { moved: 1, skipped: 2, reason: "failed" } }, false))
		.toBe("Moved 1 to Home. Dure couldn’t confirm the move for 2. Try again in a moment.");
});

it("names a busy agent in the singular and describes changed eligibility", () => {
	expect(moveMessage({ offer, outcome: { moved: 2, skipped: 1, reason: "busy" } }, true))
		.toBe("Moved 2 to Home. 1 was busy and didn't move.");
	expect(moveMessage({ offer, outcome: { moved: 2, skipped: 1, reason: "changed" } }, false))
		.toBe("Moved 2 to Home. 1 couldn’t move because the agent or account changed. Try again in a moment.");
});
