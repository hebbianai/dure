// @vitest-environment jsdom
import { beforeEach, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ create: vi.fn(), dock: vi.fn(), toast: vi.fn(), reveal: vi.fn() }));
vi.mock("@/lib/workspace/dock/localTerminal", () => ({ createLocalTerminal: mocks.create }));
vi.mock("@/lib/workspace/dock/dockRegistry", () => ({
	getDockview: mocks.dock,
	waitForDesktopDockview: async (id: string) => mocks.dock(id),
}));
vi.mock("@/lib/toast", () => ({ showErrorToast: mocks.toast }));

import { setLang } from "@/lib/i18n";
import { hmuxPaneHealthId } from "@/lib/terminal/terminalHealth";
import { registerPaneQuickCommandTarget } from "@/lib/workspace/pane/paneQuickCommandTarget";
import { useStore } from "@/store";
import { typedCommandTerminal } from "./typedCommandTerminal";

const removed = new Set<(panel: { id: string }) => void>();
const api = {
	onDidRemovePanel: (listener: (panel: { id: string }) => void) => {
		removed.add(listener);
		return { dispose: () => removed.delete(listener) };
	},
};
/** Opens it, lets `then` happen, and answers whether focus was left alone. */
async function keptFocus(then: () => void, press?: MouseEvent): Promise<boolean> {
	const type = vi.fn().mockResolvedValue(undefined);
	const open = typedCommandTerminal("ssh -- db");
	if (press) {
		window.addEventListener("click", () => open?.(), { once: true });
		window.dispatchEvent(press);
	} else open?.();
	then();
	const unregister = registerPaneQuickCommandTarget(hmuxPaneHealthId("space-a", "pane-1"), type);
	await vi.waitFor(() => expect(type).toHaveBeenCalledOnce());
	unregister();
	return type.mock.calls[0]?.[1].keepFocus;
}
const key = (kind: string, name: string, repeat = false) =>
	window.dispatchEvent(new KeyboardEvent(kind, { key: name, repeat }));
const press = (detail: number) => window.dispatchEvent(new MouseEvent("mousedown", { detail }));
beforeEach(() => {
	setLang("en");
	useStore.setState({ activeSpaceId: "space-a", setActiveSpace: mocks.reveal });
	mocks.create.mockReset().mockResolvedValue({ panelId: "pane-1" });
	mocks.dock.mockReset().mockImplementation((id) => (id === "space-a" ? api : undefined));
	mocks.toast.mockReset();
	mocks.reveal.mockReset();
});

it("types the command into a new shell once its pane takes input, and never runs it", async () => {
	const type = vi.fn().mockResolvedValue(undefined);
	typedCommandTerminal("ssh -- db")?.();
	expect(mocks.reveal).toHaveBeenCalledWith("space-a", "reveal");
	await vi.waitFor(() => expect(mocks.create).toHaveBeenCalledExactlyOnceWith({
			api,
			desktopId: "space-a",
			position: undefined,
		}));
	const unregister = registerPaneQuickCommandTarget(hmuxPaneHealthId("space-a", "pane-1"), type);
	await vi.waitFor(() =>
		expect(type).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({ text: "ssh -- db", appendEnter: false }),
			{ keepFocus: false },
		),
	);
	expect(mocks.toast).not.toHaveBeenCalled();
	unregister();
});

it.each([
	["typed", () => key("keydown", "a")],
	["pressed the mouse", () => press(1)],
])("leaves the keyboard to a person who has %s since", async (_what, act) => {
	act();
	expect(await keptFocus(act)).toBe(true);
});

it.each([
	["a modifier alone", () => key("keydown", "Shift")],
	["the second press of a double click", () => press(2)],
])("still gives the keyboard to the command after %s", async (_what, act) => {
	expect(await keptFocus(act)).toBe(false);
});

it("keeps a held Enter that clicked the button away from the command", async () => {
	const byKey = () => new MouseEvent("click", { detail: 0 });
	expect(await keptFocus(() => key("keydown", "Enter", true), byKey())).toBe(true);
	expect(await keptFocus(() => key("keyup", "Enter"), byKey())).toBe(false);
	expect(await keptFocus(() => {}, new MouseEvent("click", { detail: 1 }))).toBe(false);
});

it("ends quietly when the person closes the new pane, and can be used again", async () => {
	const open = typedCommandTerminal("ssh -- db");
	open?.();
	await vi.waitFor(() => expect(removed.size).toBe(1));
	for (const listener of [...removed]) listener({ id: "pane-1" });
	await vi.waitFor(() => expect(removed.size).toBe(0));
	await new Promise((resolve) => setTimeout(resolve, 0));
	expect(mocks.toast).not.toHaveBeenCalled();
	open?.();
	await vi.waitFor(() => expect(mocks.create).toHaveBeenCalledTimes(2));
	for (const listener of [...removed]) listener({ id: "pane-1" });
});

it("offers nothing in a window that shows no Space", () => {
	mocks.dock.mockReturnValue(undefined);
	expect(typedCommandTerminal("ssh -- db")).toBeUndefined();
});

it.each(["ssh -- db\nrm x", "ssh -- db\r", "ssh\u0003", "ssh\u001b[A"])(
	"offers nothing for %j, which a shell would act on",
	(command) => expect(typedCommandTerminal(command)).toBeUndefined(),
);

it("says when the terminal could not open", async () => {
	mocks.create.mockRejectedValue(new Error("no host"));
	typedCommandTerminal("ssh -- db")?.();
	await vi.waitFor(() =>
		expect(mocks.toast).toHaveBeenCalledWith(expect.stringMatching(/no host.*\nssh -- db$/s)),
	);
});

it("says when the terminal never took the command", async () => {
	vi.useFakeTimers();
	try {
		typedCommandTerminal("ssh -- db")?.();
		await vi.advanceTimersByTimeAsync(10_000);
		expect(mocks.toast).toHaveBeenCalledWith(
			expect.stringContaining("The pane could not accept this input."),
		);
	} finally {
		vi.useRealTimers();
	}
});

it("types into the pane it opened when the person has gone to another Space", async () => {
	mocks.create.mockImplementation(async () => {
		useStore.setState({ activeSpaceId: "space-b" });
		return { panelId: "pane-1" };
	});
	const type = vi.fn().mockResolvedValue(undefined);
	typedCommandTerminal("ssh -- db")?.();
	const unregister = registerPaneQuickCommandTarget(hmuxPaneHealthId("space-a", "pane-1"), type);
	await vi.waitFor(() => expect(type).toHaveBeenCalledOnce());
	unregister();
});

it("opens one terminal for a double click", async () => {
	const open = typedCommandTerminal("ssh -- db");
	open?.();
	open?.();
	await vi.waitFor(() => expect(mocks.create).toHaveBeenCalled());
	const unregister = registerPaneQuickCommandTarget(
		hmuxPaneHealthId("space-a", "pane-1"),
		vi.fn().mockResolvedValue(undefined),
	);
	await new Promise((resolve) => setTimeout(resolve, 0));
	expect(mocks.create).toHaveBeenCalledOnce();
	unregister();
});
