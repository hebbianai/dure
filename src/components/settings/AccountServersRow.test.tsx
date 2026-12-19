// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AccountServersRow } from "@/components/settings/AccountServersRow";
import { t } from "@/lib/i18n";

const list = vi.hoisted(() => vi.fn());
const copy = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureAccountServers", () => ({
	listAccountServers: list,
	copyAccountServers: copy,
}));
vi.mock("@/lib/ipc/dureProviderCredentialProfile", async (importOriginal) => ({
	...(await importOriginal<object>()),
	registerDureProviderCredentialProfile: vi.fn(async () => {}),
}));
const account = (id: string, name: string) => ({
	id,
	name,
	provider: "codex" as const,
	dir: `/accounts/codex-${id}`,
});
const server = (name: string) => ({
	name,
	runs: { kind: "command", text: name, argumentCount: 0 },
	secretPlaces: [],
	revision: name,
});
const click = async (target: HTMLElement) => {
	await act(async () => {
		fireEvent.click(target);
	});
};
beforeEach(() => {
	list.mockResolvedValue([server("linear"), server("sentry")]);
});
afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});
const show = () =>
	render(
		<AccountServersRow
			account={account("work", "Work")}
			others={[account("personal", "Personal")]}
		/>,
	);

it("lists an account's own servers folded, and copies the ticked ones", async () => {
	copy.mockResolvedValue([
		{ name: "linear", outcome: "copied" },
		{ name: "sentry", outcome: "not_written" },
	]);
	show();
	await screen.findByText(t("settings.accounts.serversHereMany", { count: 2 }));
	const copyTo = screen.getByRole("button", {
		name: t("settings.accounts.copyServersTo"),
		hidden: true,
	});
	expect((copyTo as HTMLButtonElement).disabled).toBe(true);
	for (const box of screen.getAllByRole("checkbox", { hidden: true })) {
		expect((box as HTMLInputElement).checked).toBe(false);
		await click(box);
	}
	fireEvent.keyDown(copyTo, { key: "Enter" });
	await click(await screen.findByRole("menuitem", { name: "Personal" }));
	await screen.findByText(
		t("settings.accounts.serversCopied", { account: "Personal", names: "linear" }),
	);
	screen.getByText(
		t("agents.servers.notCopied", {
			names: "sentry",
			account: "Personal",
			why: t("agents.servers.why.notWritten"),
		}),
	);
	// "Try it again" is one click, unless the server is another one by now.
	const ticks = () =>
		screen
			.getAllByRole("checkbox", { hidden: true })
			.map((box) => (box as HTMLInputElement).checked);
	expect(ticks()).toEqual([false, true]);
	expect(copy).toHaveBeenCalledWith(
		{ provider: "codex", from: "work", to: "personal" },
		[server("linear"), server("sentry")],
	);
});

it("shows nothing for an account without any, or without an answer", async () => {
	for (const answer of [
		() => list.mockResolvedValue([]),
		() => list.mockRejectedValue(new Error("no")),
	]) {
		answer();
		const { container, unmount } = show();
		await waitFor(() => expect(list).toHaveBeenCalled());
		expect(container.textContent).toBe("");
		unmount();
		list.mockClear();
	}
});
