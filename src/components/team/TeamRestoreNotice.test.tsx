// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TeamRestoreNotice } from "@/components/team/TeamRestoreNotice";
import { t } from "@/lib/i18n";
import { shownRestore } from "@/lib/team/restoreNotice";
import type { TeamRestored } from "@/lib/team/teamModel";

const ada = { principal: "prn-ada", handle: "ada", name: "Ada" };
const bo = { principal: "prn-bo", handle: "bo", name: "Bo" };
const cy = { principal: "prn-cy", handle: "cy" };

// Another history the host took: what it lost, never what is sent.
const parted: TeamRestored = {
	lost: [
		{ kind: "leave", person: cy },
		{ kind: "removal", person: bo, by: ada, action: "remove" },
		{ kind: "admission", person: ada, by: bo, action: "invite" },
	],
};

function notice(restored: TeamRestored, { manages = false, owner = false, outOfDate = false, putAway = [] as string[] } = {}) {
	const shown = shownRestore(restored, manages, putAway);
	if (!shown) throw new Error("nothing shown");
	const props = {
		onRemove: vi.fn(),
		onInvite: vi.fn(),
		onKeep: vi.fn(),
		onSign: vi.fn(async () => ({ taken: true as const, signed: 0 })),
		workspace: "Studio",
		manages,
	};
	const element = (next: TeamRestored = restored) => {
		const now = shownRestore(next, manages, putAway);
		return now ? (
			<TeamRestoreNotice restored={next} shown={now} outOfDate={outOfDate} owner={owner} busy={false} {...props} />
		) : null;
	};
	const { rerender } = render(element());
	return { ...props, rerender: (next: TeamRestored) => rerender(element(next)) };
}

const text = () => document.body.textContent ?? "";
const disclosure = (count: number) =>
	screen.getByRole("button", {
		name: count === 1 ? t("team.restore.changes.one") : t("team.restore.changes", { count }),
	});

afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

describe("TeamRestoreNotice", () => {
	it("folds for someone with nothing to do: what happened and how many changes, the rows once opened, never an id", () => {
		notice(parted);
		expect(text()).toContain(t("team.restore.heading"));
		expect(disclosure(3).getAttribute("aria-expanded")).toBe("false");
		expect(text()).not.toContain(t("team.restore.leave", { person: "@cy" }));
		fireEvent.click(disclosure(3));
		expect(text()).toContain(t("team.restore.removal", { by: "Ada", person: "Bo (@bo)" }));
		expect(text()).toContain(t("team.restore.admission", { by: "Bo", person: "Ada (@ada)" }));
		expect(text()).toContain(t("team.restore.leave", { person: "@cy" }));
		expect(text()).toContain(t("team.restore.ownerCan"));
		expect(text()).not.toContain("prn-");
		// No action for someone who doesn't manage the workspace from here.
		expect(screen.getAllByRole("button")).toEqual([disclosure(3)]);
	});

	it("says a shorter copy is being given back right under the heading, with no rows", () => {
		notice({ lost: [], sending: true }, { outOfDate: true });
		expect(text()).toBe(t("team.restore.heading") + t("team.restore.sendingOutOfDate"));
		expect(screen.queryByRole("button")).toBeNull();
	});

	it("says only that it can't tell, when the log this app kept does not reach", () => {
		notice({ lost: [], cannotTell: true });
		expect(text()).toBe(t("team.restore.heading") + t("team.restore.cannotTell"));
	});

	it("opens on first sight for an owner with something to do, the rows with an action first and the action right after each", () => {
		const { onRemove, onInvite } = notice(parted, { manages: true, owner: true });
		expect(disclosure(3).getAttribute("aria-expanded")).toBe("true");
		const rows = screen.getAllByRole("listitem").map((row) => row.textContent);
		expect(rows[0]?.startsWith(t("team.restore.removal", { by: "Ada", person: "Bo (@bo)" }))).toBe(true);
		expect(rows[2]).toBe(t("team.restore.leave", { person: "@cy" }));
		expect(text()).not.toContain(t("team.restore.ownerCan"));
		fireEvent.click(screen.getByRole("button", { name: t("team.restore.invite") }));
		expect(onInvite).toHaveBeenCalledTimes(1);
		fireEvent.click(screen.getByRole("button", { name: t("team.restore.remove") }));
		expect(onRemove).not.toHaveBeenCalled();
		expect(text()).toContain(t("team.flows.settings.removeQuestion", { name: "Bo (@bo)" }));
		fireEvent.click(screen.getByRole("button", { name: t("team.flows.settings.remove") }));
		expect(onRemove).toHaveBeenCalledWith(bo, expect.any(Function));
	});

	it("lets an owner keep a change as it is in that copy: the row says so, then leaves the list", () => {
		vi.useFakeTimers();
		const { onKeep } = notice(parted, { manages: true, owner: true });
		const [keep] = screen.getAllByRole("button", { name: t("team.restore.keep") });
		fireEvent.click(keep);
		expect(text()).toContain(t("team.restore.kept"));
		expect(onKeep).not.toHaveBeenCalled();
		act(() => {
			vi.advanceTimersByTime(2_000);
		});
		expect(onKeep).toHaveBeenCalledWith("removal:prn-bo");
	});

	it("keeps a question on its change while the list changes, and lets it go with the change", () => {
		const { rerender } = notice(parted, { manages: true, owner: true });
		fireEvent.click(screen.getByRole("button", { name: t("team.restore.remove") }));
		const question = t("team.flows.settings.removeQuestion", { name: "Bo (@bo)" });
		rerender({ lost: [parted.lost[2], parted.lost[1], parted.lost[0]] });
		expect(text()).toContain(question);
		// Bo's removal is made again: the question goes, and nothing stays held.
		rerender({ lost: [parted.lost[0], parted.lost[2]] });
		expect(text()).not.toContain(question);
		expect(screen.getByRole("button", { name: t("team.restore.invite") }).hasAttribute("disabled")).toBe(false);
	});

	it("reads out only the heading, and ties each action to its row", () => {
		notice(parted, { manages: true, owner: true });
		expect(screen.getAllByRole("status").map((each) => each.textContent)).toEqual([t("team.restore.heading")]);
		const remove = screen.getByRole("button", { name: t("team.restore.remove") });
		const row = document.getElementById(remove.getAttribute("aria-describedby") ?? "");
		expect(row?.textContent).toBe(t("team.restore.removal", { by: "Ada", person: "Bo (@bo)" }));
	});

	it("shows the first three changes, and all of them once asked", () => {
		const many: TeamRestored = {
			lost: Array.from({ length: 30 }, (_, index) => ({
				kind: "leave" as const,
				person: { principal: `prn-${index}`, handle: `p${index}` },
			})),
		};
		notice(many);
		fireEvent.click(disclosure(30));
		expect(screen.getAllByRole("listitem")).toHaveLength(3);
		fireEvent.click(screen.getByRole("button", { name: t("team.restore.showAll", { count: 30 }) }));
		expect(screen.getAllByRole("listitem")).toHaveLength(30);
		expect(screen.queryByRole("button", { name: t("team.restore.showAll", { count: 30 }) })).toBeNull();
	});
});
