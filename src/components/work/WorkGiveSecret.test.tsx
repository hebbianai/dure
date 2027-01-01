// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { untilTime } from "@/components/team/SecretLifetime";
import { TooltipProvider } from "@/components/ui/tooltip";
import { WorkGiveSecret } from "@/components/work/WorkGiveSecret";
import { t } from "@/lib/i18n";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import type { TeamOutcome } from "@/lib/team/teamModel";

afterEach(cleanup);

const press = (key: string) => fireEvent.click(screen.getByRole("button", { name: t(key) }));
const field = (key: string) => screen.getByLabelText(t(key)) as HTMLInputElement;
const type = (key: string, value: string) => fireEvent.change(field(key), { target: { value } });

function show(prepare: Parameters<typeof WorkGiveSecret>[0]["prepare"], kept?: Parameters<typeof WorkGiveSecret>[0]["kept"]) {
	const post = vi.fn();
	const refresh = vi.fn();
	render(
		<TooltipProvider>
			<form onSubmit={post}>
				<WorkGiveSecret prepare={prepare} kept={kept} refresh={refresh} />
			</form>
		</TooltipProvider>,
	);
	press("team.secret.sendFirst");
	return { post, refresh };
}

describe("giving a value before the agent asks", () => {
	it.each([
		["secret.no_room", "team.secret.noRoom"],
		["secret.target_unavailable", "team.secret.targetUnavailable"],
	])("explains %s before either field appears", async (reason, key) => {
		show(async () => ({ taken: false, notice: { reason } }));
		expect(document.querySelector("input")).toBeNull();
		expect(await screen.findByText(t(key))).toBeTruthy();
		expect(document.querySelector("input")).toBeNull();
	});

	it("checks the recipient, submits once outside the draft and clears the box before waiting", async () => {
		const marker = crypto.randomUUID();
		const before = useComposerDrafts.getState();
		let finish!: (outcome: TeamOutcome) => void;
		const receipt = new Promise<TeamOutcome>((resolve) => { finish = resolve; });
		let received = false;
		const give = vi.fn((name: string, value: string) => {
			received = name === "Publishing" && value === marker;
			return receipt;
		});
		const { post, refresh } = show(async () => ({ taken: true, agent: "Mint", give }));
		expect(await screen.findByText(t("team.secret.onceFor", { agent: "Mint" }))).toBeTruthy();
		const input = field("team.secret.value");
		expect(input.type).toBe("password");
		type("team.secret.value", marker);
		press("team.secret.give");
		expect(give).not.toHaveBeenCalled();
		type("team.secret.visibleLabel", " Publishing ");
		press("team.secret.give");
		expect(input.value === "").toBe(true);
		press("team.secret.give");
		expect(received).toBe(true);
		expect(give.mock.calls.length).toBe(1);
		expect(post).not.toHaveBeenCalled();
		expect(useComposerDrafts.getState()).toBe(before);
		finish({ taken: true });
		await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
		expect(refresh).toHaveBeenCalledOnce();
	});

	it("defaults to Once and puts the repeated use and exact deadline before the give", async () => {
		const nowMs = new Date(2026, 0, 1, 9, 30).getTime();
		const give = vi.fn().mockResolvedValue({ taken: true });
		show(async () => ({ taken: true, agent: "Mint", clock: { nowMs, received: Date.now() }, give }));
		const once = t("team.secret.onceFor", { agent: "Mint" });
		await screen.findByText(once);
		expect(screen.getByRole("radio", { name: t("team.secret.once") }).getAttribute("aria-checked")).toBe("true");
		type("team.secret.visibleLabel", "Publishing");
		type("team.secret.value", crypto.randomUUID());
		fireEvent.click(screen.getByRole("radio", { name: t("team.secret.until") }));
		expect(screen.queryByText(once)).toBeNull();
		const picker = screen.getByDisplayValue("2026-01-01T10:30");
		fireEvent.change(picker, { target: { value: "2026-01-09T11:10" } });
		expect(screen.getByText(t("team.secret.invalidTime"))).toBeTruthy();
		const submit = document.querySelector<HTMLButtonElement>('button[type="submit"]')!;
		expect(submit.disabled).toBe(true);
		fireEvent.change(picker, { target: { value: "2026-01-02T11:10" } });
		const at = new Date(2026, 0, 2, 11, 10).getTime();
		const words = t("team.secret.untilAny", { agent: "Mint", time: untilTime(at) });
		const note = screen.getByText((_, node) => node?.tagName === "P" && node.textContent === words);
		expect(note.querySelector("time")?.classList.contains("whitespace-nowrap")).toBe(true);
		expect(submit.textContent).toContain(t("team.secret.giveUntilThen"));
		fireEvent.click(submit);
		await waitFor(() => expect(give.mock.calls[0]?.[2]).toBe(at));
	});

	it("gives a kept value until a chosen time, under its label unless the person changes it", async () => {
		const nowMs = new Date(2026, 0, 1, 9, 30).getTime();
		const give = vi.fn().mockResolvedValue({ taken: true });
		const project = "/work/site/.git";
		show(
			async () => ({ taken: true, agent: "Mint", clock: { nowMs, received: Date.now() }, give }),
			async () => ({ taken: true, project, values: [{ id: "a", label: "Release token", project }] }),
		);
		fireEvent.click(await screen.findByRole("radio", { name: t("team.secret.until") }));
		expect(field("team.secret.visibleLabel").value).toBe("Release token");
		fireEvent.click(document.querySelector<HTMLButtonElement>('button[type="submit"]')!);
		await waitFor(() => expect(give).toHaveBeenCalledWith("Release token", { project, entry: "a" }, new Date(2026, 0, 1, 10, 30).getTime()));
	});

	it("shows the checked server login and folder before giving a saved entry ahead", async () => {
		const give = vi.fn().mockResolvedValue({ taken: true });
		const project = "/srv/atlas";
		const computer = "deploy@stage:22";
		const kept = { taken: true as const, project, values: [{ id: "release", label: "Release", project, computer }] };
		show(async () => ({ taken: true, agent: "Mint", server: { project, computer, kept, user: "deploy", host: "stage", port: 22 }, give }));
		await screen.findByRole("combobox");
		expect(document.body.textContent).toContain(t("team.secret.onceFor", { agent: t("team.secret.agentOnServer", { agent: "Mint", server: "stage" }) }));
		expect(document.body.textContent).toContain(t("team.secret.keptForServer", { login: "deploy", server: "stage", project: "atlas" }));
		expect(document.body.textContent).not.toContain(computer);
		expect(document.body.textContent).not.toContain(t("common.backend.thisComputer"));
		expect(document.querySelector('input[type="password"]')).toBeNull();
		expect(give).not.toHaveBeenCalled();
		await waitFor(() => expect(field("team.secret.visibleLabel").value).toBe("Release"));
		press("team.secret.give");
		await waitFor(() => expect(give).toHaveBeenCalledExactlyOnceWith("Release", { project, entry: "release" }, undefined));
	});

	it("shows the project the agent moved to once nothing was given or kept", async () => {
		const marker = crypto.randomUUID();
		const give = vi.fn().mockResolvedValue({ taken: false, notice: { reason: "hosting.kept_moved" } });
		const kept = vi.fn().mockResolvedValueOnce({ taken: true, project: "/work/site", values: [] })
			.mockResolvedValue({ taken: true, project: "/work/shop", values: [] });
		show(async () => ({ taken: true, agent: "Mint", give }), kept);
		fireEvent.click(await screen.findByRole("checkbox"));
		type("team.secret.visibleLabel", "Publishing");
		type("team.secret.value", marker);
		press("team.secret.give");
		expect(await screen.findByText(t("team.secret.keptMoved"))).toBeTruthy();
		expect(await screen.findByText(/ · shop · /)).toBeTruthy();
		expect(field("team.secret.value").value).toBe("");
		type("team.secret.value", marker);
		press("team.secret.give");
		await waitFor(() => expect(give).toHaveBeenLastCalledWith("Publishing", { project: "/work/shop", value: marker, keep: "Publishing" }, undefined));
	});

	it("stays open to say that a value was given and not kept", async () => {
		const marker = crypto.randomUUID();
		const give = vi.fn().mockResolvedValue({ taken: true, notice: { reason: "not_kept.kept_store" } });
		show(async () => ({ taken: true, agent: "Mint", give }), async () => ({ taken: true, project: "/work/site", values: [] }));
		await screen.findByRole("checkbox");
		type("team.secret.visibleLabel", "Publishing");
		type("team.secret.value", marker);
		fireEvent.click(screen.getByRole("checkbox"));
		press("team.secret.give");
		expect(await screen.findByText(t("team.secret.notKept"))).toBeTruthy();
		expect(give).toHaveBeenCalledWith("Publishing", { project: "/work/site", value: marker, keep: "Publishing" }, undefined);
		expect(document.querySelector('input[type="password"]')).toBeNull();
	});

	it.each(["{time}", "{time} {time}", "{agent}"])("shows the full permission sentence for name %s", async (agent) => {
		const nowMs = new Date(2026, 0, 1, 9, 30).getTime();
		show(async () => ({ taken: true, agent, clock: { nowMs, received: Date.now() }, give: vi.fn() }));
		fireEvent.click(await screen.findByRole("radio", { name: t("team.secret.until") }));
		const time = untilTime(nowMs + 3_600_000);
		const words = t("team.secret.untilAny", { agent: "Mint", time }).replace("Mint", agent);
		expect(screen.getByRole("status").textContent).toBe(words);
	});

	it("clears equal entries and a lost reply refreshes without a second send", async () => {
		const give = vi.fn().mockRejectedValue(new Error("lost reply"));
		const { refresh } = show(async () => ({ taken: true, agent: "Mint", give }));
		await screen.findByLabelText(t("team.secret.value"));
		const marker = crypto.randomUUID();
		type("team.secret.visibleLabel", marker);
		type("team.secret.value", marker);
		press("team.secret.give");
		expect(screen.getByText(t("team.secret.labelMatches"))).toBeTruthy();
		expect(field("team.secret.visibleLabel").value === "").toBe(true);
		expect(field("team.secret.value").value === "").toBe(true);
		expect(give).not.toHaveBeenCalled();
		type("team.secret.visibleLabel", "Publishing");
		type("team.secret.value", marker);
		press("team.secret.give");
		expect(await screen.findByText(t("team.secret.sendUnknown"))).toBeTruthy();
		expect(document.querySelector("input")).toBeNull();
		expect(give.mock.calls.length).toBe(1);
		expect(refresh).toHaveBeenCalledOnce();
	});

	it("rechecks a missing receipt without keeping the form or repeating the give", async () => {
		const untilMs = Date.now() + 60_000;
		const give = vi.fn().mockResolvedValue({ taken: false, notice: { reason: "secret.unknown", untilMs } });
		const prepare = vi.fn().mockResolvedValueOnce({ taken: true, agent: "Mint", give })
			.mockResolvedValueOnce({ taken: false, notice: { reason: "secret.unknown", card: { conversation: "dm", seq: 3 } } });
		show(prepare);
		await screen.findByLabelText(t("team.secret.value"));
		type("team.secret.visibleLabel", "Publishing");
		type("team.secret.value", crypto.randomUUID());
		press("team.secret.give");
		await screen.findByText(untilTime(untilMs));
		expect(document.querySelector("input")).toBeNull();
		press("common.recheck");
		expect(await screen.findByText(t("team.secret.checkMessage"))).toBeTruthy();
		expect(give).toHaveBeenCalledOnce();
	});

	it("points to the original message when the backend can identify it", async () => {
		const give = vi.fn().mockResolvedValue({ taken: false, notice: {
			reason: "secret.unknown", card: { conversation: "local", seq: 3 },
		} });
		show(async () => ({ taken: true, agent: "Mint", give }));
		await screen.findByLabelText(t("team.secret.value"));
		type("team.secret.visibleLabel", "Publishing");
		type("team.secret.value", crypto.randomUUID());
		press("team.secret.give");
		expect(await screen.findByText(t("team.secret.checkMessage"))).toBeTruthy();
		expect(screen.getByRole("button", { name: t("work.side.files.goToMessage") })).toBeTruthy();
	});

	it("clears on cancel and rechecks the target on the next opening", async () => {
		const prepare = vi.fn().mockResolvedValueOnce({ taken: true, agent: "Mint", give: vi.fn() })
			.mockResolvedValueOnce({ taken: false, notice: { reason: "secret.target_unavailable" } });
		show(prepare);
		await screen.findByLabelText(t("team.secret.value"));
		const input = field("team.secret.value");
		type("team.secret.value", crypto.randomUUID());
		press("common.cancel");
		expect(input.value === "").toBe(true);
		press("team.secret.sendFirst");
		expect(await screen.findByText(t("team.secret.targetUnavailable"))).toBeTruthy();
		expect(document.querySelector("input")).toBeNull();
	});
});
