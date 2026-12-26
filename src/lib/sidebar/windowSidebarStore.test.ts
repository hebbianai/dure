import { afterEach, expect, it, vi } from "vitest";

const key = "agent-ide-main-window-sidebar";
const selection = { containerKey: "tracker", viewId: "issues" };
const old = (tab: string) =>
	JSON.stringify({
		state: { open: false, width: 410, tab, pluginSelection: selection },
		version: 2,
	});

// Import the real window owner again without clearing the previous window's writes.
async function start(search = "") {
	vi.resetModules();
	vi.stubGlobal("location", { search });
	const { useWindowSidebarStore } = await import("./windowSidebarStore");
	return useWindowSidebarStore;
}

afterEach(() => {
	vi.restoreAllMocks();
	vi.unstubAllGlobals();
	localStorage.clear();
});

it.each(["spaces", "files", "plugin", "channels", "work"] as const)(
	"commits the move from %s before the first action and restores the next choice",
	async (tab) => {
		localStorage.setItem(key, old(tab));
		localStorage.setItem("dure:last-main-desktop", "desk-b");
		const write = vi.spyOn(localStorage, "setItem");
		const first = await start();
		const spacesTab = tab === "channels" || tab === "work" ? "spaces" : tab;
		const kept = {
			open: false,
			width: 410,
			pluginSelection: selection,
			spacesTab,
		};
		expect(first.getState()).toMatchObject({ ...kept, tab: "work" });
		expect(write).toHaveBeenCalledExactlyOnceWith(key, expect.any(String));
		expect(JSON.parse(localStorage.getItem(key)!).state).toEqual({
			...kept,
			tab: "work",
		});

		// Even closing immediately on Work keeps the way back to the deck.
		const reopened = await start();
		expect(write).toHaveBeenCalledTimes(1);
		reopened.getState().showSpaces();
		expect(reopened.getState()).toMatchObject({ ...kept, tab: spacesTab });
		expect(localStorage.getItem("dure:last-main-desktop")).toBe("desk-b");
		reopened.getState().setTab(tab);
		expect((await start()).getState()).toMatchObject({ ...kept, tab });
	},
);

it.each([
	["new", null, "spaces"],
	["broken", "{broken", "spaces"],
	["old Files", old("files"), "files"],
] as const)(
	"remembers an immediate switch to Spaces on a %s record",
	async (_, saved, spacesTab) => {
		if (saved) localStorage.setItem(key, saved);
		const first = await start();
		expect(first.getState().tab).toBe("work");
		expect(JSON.parse(localStorage.getItem(key)!).state.spacesTab).toBe(
			spacesTab,
		);
		first.getState().setTab("spaces");
		expect((await start()).getState().tab).toBe("spaces");
	},
);

it("migrates the legacy record before shared hydration can drop it", async () => {
	localStorage.setItem(
		"agent-ide",
		JSON.stringify({
			state: { sidebarOpen: true, sidebarTab: "files", sidebarWidth: 348 },
		}),
	);
	const first = await start();
	expect(first.getState()).toMatchObject({
		tab: "work",
		open: true,
		width: 348,
		spacesTab: "files",
	});
	localStorage.removeItem("agent-ide");
	const reopened = await start();
	reopened.getState().showSpaces();
	expect(reopened.getState()).toMatchObject({
		tab: "files",
		open: true,
		width: 348,
	});
});

it("leaves a window restored for a Space on its own deck without consuming the main move", async () => {
	localStorage.setItem(key, old("channels"));
	const read = vi.spyOn(localStorage, "getItem");
	const write = vi.spyOn(localStorage, "setItem");
	const other = await start("?desktop=desk-b");
	expect(other.getState()).toMatchObject({
		tab: "spaces",
		open: false,
		width: 300,
	});
	other.getState().showTab("files");
	expect(read).not.toHaveBeenCalledWith(key);
	expect(write).not.toHaveBeenCalled();
	expect((await start()).getState().tab).toBe("work");
});

it("lets a requested view win immediately, with no later startup write", async () => {
	localStorage.setItem(key, old("files"));
	const first = await start();
	expect(first.getState().tab).toBe("work");
	first.getState().showTab("channels");
	await Promise.resolve();
	expect((await start()).getState()).toMatchObject({
		tab: "channels",
		open: true,
		spacesTab: "files",
	});
});

it("retries an interrupted first save only at the next start", async () => {
	localStorage.setItem(key, old("files"));
	const write = vi.spyOn(localStorage, "setItem").mockImplementationOnce(() => {
		throw new Error("full");
	});
	expect((await start()).getState().tab).toBe("work");
	expect(write).toHaveBeenCalledTimes(1);
	expect(localStorage.getItem(key)).toBe(old("files"));
	expect((await start()).getState().tab).toBe("work");
	expect((await start()).getState().spacesTab).toBe("files");
	expect(write).toHaveBeenCalledTimes(2);
});

it("opens on Work when obtaining localStorage itself throws", async () => {
	const descriptor = Object.getOwnPropertyDescriptor(
		globalThis,
		"localStorage",
	)!;
	Object.defineProperty(globalThis, "localStorage", {
		configurable: true,
		get() {
			throw new Error("unavailable");
		},
	});
	try {
		expect((await start()).getState().tab).toBe("work");
	} finally {
		Object.defineProperty(globalThis, "localStorage", descriptor);
	}
});

it("stays usable when storage refuses reads and writes", async () => {
	const blocked = () => {
		throw new Error("denied");
	};
	vi.spyOn(localStorage, "getItem").mockImplementation(blocked);
	const write = vi.spyOn(localStorage, "setItem").mockImplementation(blocked);
	const first = await start();
	expect(first.getState()).toMatchObject({ tab: "work", spacesTab: "spaces" });
	first.getState().showSpaces();
	expect(first.getState().tab).toBe("spaces");
	expect(write).toHaveBeenCalledTimes(2);
});
