// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TeamRestoreNotice } from "@/components/team/TeamRestoreNotice";
import { t } from "@/lib/i18n";
import type { TeamRestored } from "@/lib/team/teamModel";

const ada = { principal: "prn-ada", handle: "ada", name: "Ada" };
const bo = { principal: "prn-bo", handle: "bo", name: "Bo" };

const restored: TeamRestored = {
	lost: [
		{ kind: "removal", person: bo, by: ada, action: "remove" },
		{ kind: "admission", person: ada, by: bo, action: "invite" },
		{ kind: "leave", person: bo },
	],
	sending: true,
};

function shown(props: Partial<Parameters<typeof TeamRestoreNotice>[0]> = {}) {
	const onRemove = vi.fn();
	const onInvite = vi.fn();
	render(
		<TeamRestoreNotice
			restored={restored}
			outOfDate={false}
			owner={false}
			manages={false}
			busy={false}
			onRemove={onRemove}
			onInvite={onInvite}
			{...props}
		/>,
	);
	return { onRemove, onInvite };
}

const text = () => document.body.textContent ?? "";

afterEach(cleanup);

describe("TeamRestoreNotice", () => {
	it("tells everyone what the copy is missing, change by change, by name and handle and never by id", () => {
		shown({ outOfDate: true });
		expect(text()).toContain(t("team.restore.heading"));
		expect(text()).toContain(t("team.restore.removal", { by: "Ada", person: "Bo (@bo)" }));
		expect(text()).toContain(t("team.restore.admission", { by: "Bo", person: "Ada (@ada)" }));
		expect(text()).toContain(t("team.restore.leave", { person: "Bo (@bo)" }));
		expect(text()).toContain(t("team.restore.sending"));
		expect(text()).toContain(t("team.restore.outOfDate"));
		expect(text()).not.toContain("prn-");
		// Someone who is no owner gets no action, and is told an owner can.
		expect(screen.queryByRole("button")).toBeNull();
		expect(text()).toContain(t("team.restore.ownerCan"));
	});

	it("says only that it can't tell, when the log this app kept does not reach", () => {
		shown({ restored: { lost: [], cannotTell: true } });
		expect(text()).toContain(t("team.restore.cannotTell"));
		expect(screen.queryByRole("list")).toBeNull();
		expect(text()).not.toContain(t("team.restore.ownerCan"));
	});

	it("lets an owner who manages the workspace remove again after confirming in the row, and invite again", () => {
		const { onRemove, onInvite } = shown({ owner: true, manages: true });
		expect(text()).not.toContain(t("team.restore.ownerCan"));
		fireEvent.click(screen.getByRole("button", { name: t("team.restore.invite") }));
		expect(onInvite).toHaveBeenCalledTimes(1);
		fireEvent.click(screen.getByRole("button", { name: t("team.restore.remove") }));
		expect(onRemove).not.toHaveBeenCalled();
		expect(text()).toContain(t("team.flows.settings.removeQuestion", { name: "Bo (@bo)" }));
		fireEvent.click(screen.getByRole("button", { name: t("team.flows.settings.remove") }));
		expect(onRemove).toHaveBeenCalledWith(bo, expect.any(Function));
	});

	it("keeps a question on its change while the list changes, and lets it go with the change", () => {
		const props = {
			outOfDate: false,
			owner: true,
			manages: true,
			busy: false,
			onRemove: vi.fn(),
			onInvite: vi.fn(),
		};
		const { rerender } = render(<TeamRestoreNotice restored={restored} {...props} />);
		fireEvent.click(screen.getByRole("button", { name: t("team.restore.remove") }));
		const question = t("team.flows.settings.removeQuestion", { name: "Bo (@bo)" });
		// A change before it is made again: the question stays on Bo's removal.
		rerender(<TeamRestoreNotice restored={{ lost: restored.lost.slice(0) }} {...props} />);
		rerender(<TeamRestoreNotice restored={{ lost: [restored.lost[2], restored.lost[0]] }} {...props} />);
		expect(text()).toContain(question);
		// Bo's removal is made again: the question goes, and nothing stays held.
		rerender(<TeamRestoreNotice restored={{ lost: restored.lost.slice(1) }} {...props} />);
		expect(text()).not.toContain(question);
		expect(screen.getByRole("button", { name: t("team.restore.invite") }).hasAttribute("disabled")).toBe(false);
	});

	it("reads out only the heading when the notice comes, and ties each action to its row", () => {
		shown({ owner: true, manages: true });
		expect(screen.getAllByRole("status").map((each) => each.textContent)).toEqual([t("team.restore.heading")]);
		const remove = screen.getByRole("button", { name: t("team.restore.remove") });
		const row = document.getElementById(remove.getAttribute("aria-describedby") ?? "");
		expect(row?.textContent).toBe(t("team.restore.removal", { by: "Ada", person: "Bo (@bo)" }));
	});

	it("offers nothing to an owner who doesn't manage the workspace from here, and doesn't send them to an owner", () => {
		shown({ owner: true, manages: false });
		expect(screen.queryByRole("button")).toBeNull();
		expect(text()).not.toContain(t("team.restore.ownerCan"));
	});
});
