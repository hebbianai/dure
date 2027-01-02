import { describe, expect, it, vi } from "vitest";
import { t } from "./i18n";
import { renderFailedStart, showRemoval } from "./workFailedStart";
import type { FailedStart } from "./workList";

const start: FailedStart = {
	agentId: "agent-1", name: "release-draft", providerId: "codex", projectName: "Atlas", hubId: "hub-1",
	computer: "MacBook Pro", reachable: true, removable: true,
	startFailedAtMs: 123, stage: "runtime_launch", reason: "agent_runtime_workspace_unavailable",
};
const remove = (sheet: HTMLElement) => sheet.querySelector<HTMLButtonElement>("[data-remove]");

it("Android Back dismisses a warning while Cancel takes the person to the Chat", () => {
	const view = document.createElement("div");
	const set = vi.fn(), openChat = vi.fn();
	const source = { kind: "hub" as const, id: "hub", boxId: "local", place: "hub", label: "Computer", holder: undefined };
	const removeConfirm = { hubId: "hub", agentId: "agent", sessionId: "agent", title: "Draft", source, chat: source,
		unsent: { draft: true, queued: 0 }, openChat };
	let back = () => {};
	showRemoval(view, { removeConfirm }, set, (dismiss) => { back = dismiss; return dismiss; }, { remove: vi.fn() }, () => undefined);
	back();
	expect(set).toHaveBeenCalledWith({ removeConfirm: undefined });
	expect(openChat).not.toHaveBeenCalled();
	view.querySelector("button")?.click();
	expect(openChat).toHaveBeenCalledOnce();
});

describe("a failed start's sheet", () => {
	it("shows a declined folder alone in muted text", () => {
		const sheet = renderFailedStart({ ...start, stage: "folder_not_trusted", reason: undefined }, () => {}, () => {});
		expect(sheet.querySelector(".failed-start__reason")?.textContent).toBe(t("agents.startFailure.folderNotTrusted"));
		expect(sheet.querySelector(".failed-start__reason--muted")).toBeTruthy();
		expect(sheet.querySelector(".session-row__badge")).toBeNull();
		expect(remove(sheet)?.disabled).toBe(false);
	});

	it("asks to remove exactly the failure it shows", () => {
		const ask = vi.fn();
		const sheet = renderFailedStart(start, () => {}, ask);
		expect(sheet.textContent).toContain("Atlas · MacBook Pro");
		remove(sheet)?.click();
		expect(ask).toHaveBeenCalledWith({ title: "release-draft", agentId: "agent-1", hubId: "hub-1", startFailedAtMs: 123 });
	});

	it("says that the start failed when a newer computer names a step this phone doesn't know", () => {
		for (const reason of [undefined, start.reason]) {
			const sheet = renderFailedStart({ ...start, stage: "other", reason }, () => {}, () => {});
			expect(sheet.querySelector(".failed-start__reason")?.textContent).toBe(t("agents.startFailure.general"));
		}
	});

	it("says why Remove is off while the computer can't be reached", () => {
		const sheet = renderFailedStart({ ...start, reachable: false }, () => {}, () => {});
		expect(remove(sheet)?.disabled).toBe(true);
		const why = sheet.querySelector(`#${remove(sheet)?.getAttribute("aria-describedby")}`);
		expect(why?.textContent).toBe(t("talk.unreachable", { computer: "MacBook Pro" }));
	});

	it("says where to remove an agent on a server", () => {
		for (const reachable of [true, false]) {
			const sheet = renderFailedStart({ ...start, reachable, removable: false }, () => {}, () => {});
			expect(remove(sheet)).toBeNull();
			expect(sheet.textContent).toContain(t("work.failedStart.removeOnComputer"));
			expect(sheet.textContent).not.toContain(t("talk.unreachable", { computer: "MacBook Pro" }));
		}
	});
});
