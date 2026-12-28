// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SecretForm } from "@/components/team/SecretForm";
import { t } from "@/lib/i18n";
import type { GivenSecret, KeptChoices, KeptValue, TeamOutcome } from "@/lib/team/teamModel";

afterEach(cleanup);

const MARKER = "mk-4625-a1b2c3d4e5";
const token: KeptValue = { id: "a".repeat(32), label: "NPM token ", project: "/work/site/.git", lastGiven: { atMs: Date.now() - 7_200_000, agent: "release-fix" } };
const other: KeptValue = { id: "b".repeat(32), label: "Test token", project: "/work/site/.git" };
const kept = (...values: KeptValue[]): KeptChoices => ({ taken: true, project: "/work/site/.git", values });

function shows(choices: KeptChoices, outcome: TeamOutcome = { taken: true }) {
	const give = vi.fn<(secret: GivenSecret) => Promise<TeamOutcome>>(async () => outcome);
	const form = (now: KeptChoices) => (
		<SecretForm label="npm token" off={false} kept={now} keepAs="npm token" give={give} cancel={() => {}} cancelText="Decline" />
	);
	const view = render(form(choices));
	return { give, now: (next: KeptChoices) => view.rerender(form(next)) };
}
const giveButton = () => screen.getByRole("button", { name: t("team.secret.give") });
const box = () => document.querySelector<HTMLInputElement>('input[type="password"]');
const type = (value: string) => {
	const input = box();
	if (!input) throw new Error("no box to type in");
	fireEvent.change(input, { target: { value } });
};

describe("the field a password or key is given in (#4625)", () => {
	it("stands the project's only kept value in the field, by label, and gives it with one press", async () => {
		const { give } = shows(kept(token));
		expect(screen.getByRole("combobox").textContent).toContain("NPM token");
		expect(screen.getByText(/release-fix/)).toBeTruthy();
		expect(box()).toBeNull();
		fireEvent.click(giveButton());
		await waitFor(() => expect(give).toHaveBeenCalledWith({ project: token.project, entry: token.id }));
	});

	it("doesn't choose the only kept value for a request with another name", async () => {
		const { give } = shows(kept(other));
		expect(screen.getByRole("combobox").textContent).toContain(t("team.secret.chooseOrType"));
		expect(box()).toBeNull();
		expect(giveButton()).toHaveProperty("disabled", true);
		fireEvent.submit(giveButton());
		expect(give).not.toHaveBeenCalled();
	});

	it("chooses none of several", () => {
		const { give } = shows(kept(token, other));
		expect(screen.getByRole("combobox").textContent).toContain(t("team.secret.chooseOrType"));
		expect(giveButton()).toHaveProperty("disabled", true);
		fireEvent.submit(giveButton());
		expect(give).not.toHaveBeenCalled();
	});

	it("offers to keep a typed value, off each time, under the person's own label", () => {
		const { give } = shows(kept());
		const keep = screen.getByRole("checkbox", { name: t("team.secret.keep") });
		expect(keep).toHaveProperty("checked", false);
		type("482913");
		fireEvent.click(giveButton());
		expect(give).toHaveBeenLastCalledWith("482913");
		type(MARKER);
		fireEvent.click(keep);
		const label = screen.getByLabelText(t("common.name"));
		expect(label).toHaveProperty("value", "npm token");
		expect(screen.getByText(t("team.secret.nameShown"))).toBeTruthy();
		fireEvent.change(label, { target: { value: "Release token" } });
		fireEvent.click(giveButton());
		expect(give).toHaveBeenLastCalledWith({ project: "/work/site/.git", value: MARKER, keep: "Release token" });
		expect(document.body.innerHTML).not.toContain(MARKER);
	});

	it("does not keep a value as its own label", () => {
		const { give } = shows(kept());
		type(MARKER);
		fireEvent.click(screen.getByRole("checkbox"));
		fireEvent.change(screen.getByLabelText(t("common.name")), { target: { value: MARKER } });
		fireEvent.click(giveButton());
		expect(give).not.toHaveBeenCalled();
		expect(screen.getByText(t("team.secret.keptInvalid"))).toBeTruthy();
	});

	it("has the box open for typing once a kept value can't be read", async () => {
		const { give } = shows(kept(token), { taken: false, notice: { reason: "hosting.kept_store" } });
		fireEvent.click(giveButton());
		expect(await screen.findByText(t("team.secret.keptUnreadable"))).toBeTruthy();
		// Nothing to choose from, nor to keep in: the line and the box alone.
		expect(screen.queryByRole("combobox")).toBeNull();
		expect(screen.queryByRole("checkbox")).toBeNull();
		type(MARKER);
		fireEvent.click(giveButton());
		expect(give).toHaveBeenLastCalledWith(MARKER);
	});

	it("has the box and no Keep where the list can't be read, and neither line nor Keep where nothing is kept", () => {
		const { now } = shows({ taken: false, notice: { reason: "hosting.kept_store" } });
		expect(screen.getByText(t("team.secret.keptUnreadable"))).toBeTruthy();
		expect(box()).toBeTruthy();
		expect(screen.queryByRole("checkbox")).toBeNull();
		now(undefined);
		expect(screen.queryByText(t("team.secret.keptUnreadable"))).toBeNull();
		expect(screen.queryByRole("checkbox")).toBeNull();
		expect(screen.queryByRole("combobox")).toBeNull();
	});

	it("leaves what the person began to type when the kept values come later", () => {
		const { now, give } = shows(undefined);
		type(MARKER);
		now(kept(token));
		expect(box()?.value).toBe(MARKER);
		fireEvent.click(giveButton());
		expect(give).toHaveBeenLastCalledWith(MARKER);
	});
});
