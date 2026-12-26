import { describe, expect, it, vi } from "vitest";
import { t } from "./i18n";
import { renderFailedStart } from "./workFailedStart";
import type { FailedStart } from "./workList";

const start: FailedStart = {
	agentId: "agent-1", name: "release-draft", providerId: "codex", projectName: "Atlas", hubId: "hub-1",
	computer: "MacBook Pro", reachable: true, removable: true,
	startFailedAtMs: 123, stage: "runtime_launch", reason: "agent_runtime_workspace_unavailable",
};
const remove = (sheet: HTMLElement) => sheet.querySelector<HTMLButtonElement>("[data-remove]");

describe("a failed start's sheet", () => {
	it("asks to remove exactly the failure it shows", () => {
		const ask = vi.fn();
		const sheet = renderFailedStart(start, () => {}, ask);
		expect(sheet.textContent).toContain("Atlas · MacBook Pro");
		remove(sheet)?.click();
		expect(ask).toHaveBeenCalledWith({ title: "release-draft", agentId: "agent-1", hubId: "hub-1", startFailedAtMs: 123 });
	});

	it("says why Remove is off while the computer can't be reached", () => {
		const sheet = renderFailedStart({ ...start, reachable: false }, () => {}, () => {});
		expect(remove(sheet)?.disabled).toBe(true);
		const why = sheet.querySelector(`#${remove(sheet)?.getAttribute("aria-describedby")}`);
		expect(why?.textContent).toBe(t("talk.unreachable", { computer: "MacBook Pro" }));
	});

	it("offers no Remove for an agent on a server", () => {
		for (const reachable of [true, false]) {
			const sheet = renderFailedStart({ ...start, reachable, removable: false }, () => {}, () => {});
			expect(remove(sheet)).toBeNull();
			expect(sheet.textContent).not.toContain(t("talk.unreachable", { computer: "MacBook Pro" }));
		}
	});
});
