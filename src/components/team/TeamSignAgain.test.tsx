// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TeamSignAgain } from "@/components/team/TeamSignAgain";
import { t } from "@/lib/i18n";
import type { TeamOwnAgain } from "@/lib/team/teamModel";

const eve = { principal: "prn-eve", handle: "eve", name: "Eve" };
const zed = { principal: "prn-zed", handle: "zed" };
const kim = { principal: "prn-kim", handle: "kim", name: "Kim" };

const sign: TeamOwnAgain = {
	state: "sign",
	changes: [
		{ kind: "removal", person: eve },
		{ kind: "admission", person: zed, role: "member" },
	],
	cannot: [{ change: { kind: "admission", person: kim, role: "owner" }, why: "ownerUnbound" }],
};

function shown(
	own: TeamOwnAgain | undefined,
	{
		manages = true,
		noOwnerLeft = false,
		answer = { taken: true as const, signed: 2 } as Awaited<ReturnType<Parameters<typeof TeamSignAgain>[0]["onSign"]>>,
	} = {},
) {
	const onSign = vi.fn(async () => answer);
	render(<TeamSignAgain own={own} noOwnerLeft={noOwnerLeft} workspace="Studio" manages={manages} onSign={onSign} />);
	return onSign;
}

const text = () => document.body.textContent ?? "";

afterEach(cleanup);

describe("TeamSignAgain", () => {
	it("says how many of the person's own changes the copy is missing, and lists them in a sheet as they will be signed", async () => {
		const onSign = shown(sign);
		expect(text()).toContain(t("team.restore.own.count", { count: 2 }));
		fireEvent.click(screen.getByRole("button", { name: t("team.restore.own.sign") }));
		const sheet = screen.getByRole("dialog", { name: t("team.restore.sheet.title") });
		expect(sheet.textContent).toContain(t("team.restore.sheet.description", { workspace: "Studio" }));
		const rows = [...sheet.querySelectorAll("li")].map((row) => row.textContent);
		expect(rows[0]).toBe(`${t("team.restore.sheet.remove", { handle: "@eve" })}Eve`);
		expect(rows[1]).toBe(t("team.restore.sheet.admit.member", { handle: "@zed" }));
		// What can't be signed, and why.
		expect(sheet.textContent).toContain(t("team.restore.sheet.cannot"));
		expect(rows[2]).toContain(t("team.restore.why.ownerUnbound"));
		expect(text()).not.toContain("prn-");
		// Nothing is signed until the sheet's button, and the sheet closes once it was.
		expect(onSign).not.toHaveBeenCalled();
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("team.restore.sheet.confirm") }));
		});
		expect(onSign).toHaveBeenCalledTimes(1);
		expect(screen.queryByRole("dialog")).toBeNull();
	});

	it("offers no signing where the person's keys here can't sign", () => {
		shown(sign, { manages: false });
		expect(text()).toContain(t("team.restore.own.count", { count: 2 }));
		expect(screen.queryByRole("button")).toBeNull();
	});

	it("says why the person can't sign their changes again", () => {
		shown({ state: "notAnOwner", back: { by: "owner", owner: eve } });
		expect(text()).toBe(t("team.restore.own.backBy", { owner: "Eve" }));
		cleanup();
		shown({ state: "notAnOwner", back: { by: "newInvite" } });
		expect(text()).toBe(t("team.restore.own.newInvite"));
		cleanup();
		shown(undefined, { noOwnerLeft: true });
		expect(text()).toBe(t("team.restore.noOwnerLeft"));
	});

	it("shows why changes can't be signed again, with nothing to sign", () => {
		shown({ state: "sign", changes: [], cannot: sign.cannot });
		expect(text()).toContain(t("team.restore.own.cannotOnly"));
		fireEvent.click(screen.getByRole("button", { name: t("team.restore.own.why") }));
		expect(screen.queryByRole("button", { name: t("team.restore.sheet.confirm") })).toBeNull();
	});

	it("keeps the sheet open and says why, when nothing could be signed as it was worked out", async () => {
		shown(sign, { answer: { taken: true, signed: 0, unsigned: "unread" } });
		fireEvent.click(screen.getByRole("button", { name: t("team.restore.own.sign") }));
		await act(async () => {
			fireEvent.click(screen.getByRole("button", { name: t("team.restore.sheet.confirm") }));
		});
		expect(screen.getByRole("dialog")).toBeTruthy();
		expect(text()).toContain(t("team.restore.sheet.unsigned.unread"));
	});

	it("says while Dure still reads what the host keeps", () => {
		shown({ state: "unread" });
		expect(text()).toBe(t("team.restore.own.unread"));
	});

	it("says what went, and why the rest did not, when it stopped partway or the host's list moved", async () => {
		const press = async () => {
			fireEvent.click(screen.getByRole("button", { name: t("team.restore.own.sign") }));
			await act(async () => {
				fireEvent.click(screen.getByRole("button", { name: t("team.restore.sheet.confirm") }));
			});
		};
		shown(sign, { answer: { taken: true, signed: 1, stopped: { reason: "key_in_use" } } });
		await press();
		expect(screen.getByRole("dialog")).toBeTruthy();
		expect(text()).toContain(t("team.restore.sheet.went.one"));
		cleanup();
		shown(sign, { answer: { taken: true, signed: 2, moved: true } });
		await press();
		expect(text()).toContain(t("team.restore.sheet.went", { count: 2 }));
		expect(text()).toContain(t("team.restore.sheet.moved"));
	});

	it("shows an admission to a role this build has no word for among those that can't be signed", () => {
		shown({
			state: "sign",
			changes: [],
			cannot: [{ change: { kind: "admission", person: zed }, why: "unknownRole" }],
		});
		fireEvent.click(screen.getByRole("button", { name: t("team.restore.own.why") }));
		expect(text()).toContain(t("team.restore.sheet.admit.unknown", { handle: "@zed" }));
		expect(text()).toContain(t("team.restore.why.unknownRole"));
	});
});
