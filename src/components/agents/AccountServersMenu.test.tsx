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
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { useAccountServersOffer } from "@/components/agents/useAccountServersOffer";
import { useAccountServersLeft } from "@/lib/agents/accountServersLeft";
import { accountOfLoginId } from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import type { AccountServer } from "@/lib/ipc/dureAccountServers";

const list = vi.hoisted(() => vi.fn());
const copy = vi.hoisted(() => vi.fn());
const openPath = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("@/lib/ipc/dureAccountServers", () => ({
	listAccountServers: list,
	copyAccountServers: copy,
}));
const register = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("@/lib/ipc/dureProviderCredentialProfile", async (importOriginal) => ({
	...(await importOriginal<object>()),
	registerDureProviderCredentialProfile: register,
}));
const toast = vi.hoisted(() => vi.fn());
vi.mock("@/lib/toast", () => ({ showErrorToast: toast, showToast: toast }));
vi.mock("@/lib/platform/externalOpen", () => ({ openExternalPath: openPath }));
vi.mock("@/components/agents/RecoveryPinMenuItem", () => ({
	RecoveryPinMenuItem: () => null,
}));

const linear: AccountServer = {
	name: "linear",
	runs: { kind: "command", text: "npx", argumentCount: 3 },
	secretPlaces: [{ place: "env", names: ["LINEAR_KEY"] }],
	revision: "r1",
};
const docs: AccountServer = {
	name: "do\u200bcs",
	runs: { kind: "address", text: "mcp.example.com" },
	secretPlaces: [],
	revision: "r2",
};
const accounts = ["work", "personal"].map((id) => ({
	id,
	provider: "codex" as const,
	name: id === "work" ? "Work" : "Personal",
	dir: `/accounts/codex-${id}`,
}));
const switched = vi.fn(async (_id: string | null) => {});

function Menu({ current = "work", enabled = true, open = true }) {
	const { offer, switchTo } = useAccountServersOffer({
		agentId: "a",
		provider: "codex",
		accounts,
		currentId: current,
		enabled,
		open,
	});
	return (
		<AgentCredentialSwitcher
			agentId="a"
			provider="codex"
			accounts={accounts}
			currentAccount={accountOfLoginId(accounts, current)}
			followsGlobal={false}
			accountBusy={false}
			disabled={false}
			disabledTitle=""
			open={open}
			onOpenChange={() => {}}
			onSwitch={(id) =>
				void switchTo(id, () => switched(id)).catch(() => {})
			}
			onApplyNow={() => {}}
			onCancel={() => {}}
			servers={offer}
		/>
	);
}
const item = (name: string | RegExp) => screen.getByRole("menuitem", { name });
const tick = (name: RegExp) => screen.getByRole("menuitemcheckbox", { name });
const click = async (target: HTMLElement) => {
	await act(async () => {
		fireEvent.click(target);
	});
};

beforeEach(() => {
	useAccountServersLeft.setState({ byAgent: {} });
	list.mockResolvedValue([linear, docs]);
	copy.mockImplementation(async (_: unknown, servers: AccountServer[]) =>
		servers.map(({ name }) => ({ name, outcome: "copied" })),
	);
});
afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

const stays = () =>
	screen.findByRole("menuitem", {
		name: new RegExp(t("agents.servers.stayMany", { account: "Work", count: 2 })),
	});

it("says folded which servers stay, and a switch nobody touched it for copies nothing", async () => {
	render(<Menu />);
	const line = await stays();
	expect(line.textContent).toContain("linear, do<U+200B>cs");
	expect(line.getAttribute("aria-expanded")).toBe("false");
	expect(screen.queryAllByRole("menuitemcheckbox")).toEqual([]);
	await click(item(/^Personal/));
	await waitFor(() => expect(switched).toHaveBeenCalledWith("personal"));
	expect(copy).not.toHaveBeenCalled();
	expect(useAccountServersLeft.getState().byAgent.a).toBeUndefined();
});

it("offers the servers of an account whose login goes by its folder's name under that account (#3930)", async () => {
	render(<Menu current="codex-work" />);
	await click(await stays());
	await click(item(/config\.toml/));
	expect(openPath).toHaveBeenCalledWith("/accounts/codex-work/config.toml");
	expect(list).toHaveBeenCalledWith(
		expect.objectContaining({ from: "codex-work" }),
	);
});

it("ticks nothing by itself, and says what a server runs and where it holds values", async () => {
	render(<Menu />);
	await click(await stays());
	const boxes = screen.getAllByRole("menuitemcheckbox");
	expect(boxes.map((box) => box.getAttribute("aria-checked"))).toEqual([
		"false",
		"false",
	]);
	const runs = t("agents.servers.withArguments", { program: "npx", count: 3 });
	const holds = t("agents.servers.holds", { places: "env (LINEAR_KEY)" });
	expect(boxes[0].textContent).toBe(`linear${runs}${holds}`);
	expect(boxes[1].textContent).toContain("mcp.example.com");
	// What becomes of a browser login matters once the server goes along.
	const login = t("agents.servers.browserLogin");
	expect(boxes[1].textContent).not.toContain(login);
	await click(boxes[1]);
	expect(tick(/cs/).textContent).toContain(login);
	await click(item(t("agents.servers.showIn", { file: "config.toml" })));
	expect(openPath).toHaveBeenCalledWith("/accounts/codex-work/config.toml");
});

it("copies what is ticked before it asks for the switch", async () => {
	const order: string[] = [];
	// An account nothing ran on yet is new to the backend.
	register.mockImplementationOnce(async () => void order.push("register"));
	copy.mockImplementation(async () => {
		order.push("copy");
		return [{ name: "linear", outcome: "copied" }];
	});
	switched.mockImplementationOnce(async () => void order.push("switch"));
	render(<Menu />);
	await click(await stays());
	await click(tick(/linear/));
	// Folded again, the line says what goes along.
	expect((await stays()).textContent).not.toContain("linear");
	await click(await stays());
	expect((await stays()).textContent).toContain(
		t("agents.servers.along", { names: "linear" }),
	);
	await click(item(/^Personal/));
	await waitFor(() => expect(order).toEqual(["register", "copy", "switch"]));
	expect(copy).toHaveBeenCalledWith(
		{ provider: "codex", from: "work", to: "personal" },
		[linear],
	);
});

it("switches all the same when a copy fails, and says afterwards what is missing", async () => {
	copy.mockResolvedValue([{ name: "linear", outcome: "not_written" }]);
	const view = render(<Menu />);
	await click(await stays());
	await click(tick(/linear/));
	await click(item(/^Personal/));
	await waitFor(() => expect(switched).toHaveBeenCalledWith("personal"));
	view.rerender(<Menu current="personal" />);
	const said = t("agents.servers.notCopied", {
		names: "linear",
		account: "Personal",
		why: t("agents.servers.why.notWritten"),
	});
	await screen.findByText(said);
	// The menu is closed by then, so it is also said at once.
	expect(toast).toHaveBeenCalledWith(said);
	expect(list).toHaveBeenLastCalledWith({
		provider: "codex",
		from: "work",
		to: "personal",
	});
	copy.mockRejectedValue(new Error("gone"));
	await click(
		item(new RegExp(t("agents.servers.stayedMany", { account: "Work", count: 2 }))),
	);
	await click(tick(/linear/));
	await click(item(t("agents.servers.copyOne", { account: "Personal" })));
	await screen.findByText(new RegExp(t("agents.servers.why.failed")));
	expect(switched).toHaveBeenCalledTimes(1);
});

it("copies nothing that was ticked in another menu, or changed since", async () => {
	const view = render(<Menu />);
	await click(await stays());
	await click(tick(/linear/));
	view.rerender(<Menu open={false} />);
	list.mockResolvedValue([{ ...linear, revision: "changed" }, docs]);
	view.rerender(<Menu />);
	await waitFor(() => expect(list).toHaveBeenCalledTimes(2));
	await click(await stays());
	expect(tick(/linear/).getAttribute("aria-checked")).toBe("false");
	await click(item(/^Personal/));
	await waitFor(() => expect(switched).toHaveBeenCalled());
	expect(copy).not.toHaveBeenCalled();
});

it("says when the other account has one of that name, and keeps the line when a switch fails", async () => {
	copy.mockResolvedValue([{ name: "linear", outcome: "already_there" }]);
	useAccountServersLeft
		.getState()
		.set("a", { from: "work", to: "personal", notCopied: [] });
	switched.mockRejectedValueOnce(new Error("busy"));
	render(<Menu current="personal" />);
	await click(
		await screen.findByRole("menuitem", {
			name: new RegExp(
				t("agents.servers.stayedMany", { account: "Work", count: 2 }),
			),
		}),
	);
	await click(tick(/linear/));
	await click(item("Work"));
	await waitFor(() => expect(switched).toHaveBeenCalledWith("work"));
	expect(toast).toHaveBeenCalledWith(
		t("agents.servers.notCopied", {
			names: "linear",
			account: "Work",
			why: t("agents.servers.why.alreadyThere"),
		}),
	);
	expect(useAccountServersLeft.getState().byAgent.a).toMatchObject({
		from: "work",
		to: "personal",
	});
});

it("offers them after a switch Dure made by itself, until somebody leaves them there", async () => {
	useAccountServersLeft
		.getState()
		.set("a", { from: "work", to: "personal", notCopied: [] });
	render(<Menu current="personal" />);
	await click(
		await screen.findByRole("menuitem", {
			name: new RegExp(
				t("agents.servers.stayedMany", { account: "Work", count: 2 }),
			),
		}),
	);
	const none = item(t("agents.servers.copyMany", { account: "Personal", count: 0 }));
	expect(none.getAttribute("aria-disabled")).toBe("true");
	list.mockResolvedValue([]);
	await click(item(t("agents.servers.leave", { account: "Work" })));
	expect(useAccountServersLeft.getState().byAgent.a).toBeUndefined();
	await waitFor(() => expect(list).toHaveBeenCalledTimes(2));
	expect(screen.queryByRole("menuitem", { name: /Work.*2|2.*Work/ })).toBeNull();
});

it("is as it was without servers, without an answer, and for accounts elsewhere", async () => {
	for (const answer of [
		() => list.mockResolvedValue([]),
		() => list.mockRejectedValue(new Error("backend_operation_unsupported")),
	]) {
		answer();
		const view = render(<Menu />);
		await waitFor(() => expect(list).toHaveBeenCalled());
		await act(async () => {});
		expect(screen.getAllByRole("menuitem")).toHaveLength(3);
		view.unmount();
		list.mockClear();
	}
	render(<Menu enabled={false} />);
	expect(list).not.toHaveBeenCalled();
});
