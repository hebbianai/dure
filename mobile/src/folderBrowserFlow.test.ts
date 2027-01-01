// @vitest-environment jsdom

import { describe, expect, it, vi } from "vitest";
import {
	createFolderBrowserFlow,
	type FolderBrowserFlowPorts,
	type FolderBrowserScreen,
} from "./folderBrowserFlow";
const hub = { hubId: "h1", boxLabel: "mac-mini" };

describe("folder browser flow", () => {
	it("switches paired hubs and chooses a folder on the selected computer", async () => {
		let current: FolderBrowserScreen | undefined;
		const choose = vi.fn();
		const show = vi.fn((screen: FolderBrowserScreen) => {
			current = screen.kind === "folder-browser" ? screen : undefined;
		});
		const flow = createFolderBrowserFlow({
			browse: async (hubId) => ({
				ok: true,
				path: `/Users/${hubId}`,
				entries: [],
				detail: null,
				code: null,
			}),
			create: vi.fn(),
			close: vi.fn(),
			choose,
			show,
			remember: (screen) => {
				current = screen;
			},
			current: () => current,
			describeError: String,
		});
		flow.open(hub, [
			{ id: "h1", label: "mac-mini" },
			{ id: "h2", label: "Dure" },
		]);
		await vi.waitFor(() => expect(current?.stage.kind).toBe("ready"));
		if (!current) throw new Error("folder browser did not open");

		const menu = flow.render({ ...current, hostOpen: true });
		menu
			.querySelectorAll<HTMLButtonElement>(".folder-browser__host-option")[1]
			?.click();

		await vi.waitFor(() => expect(current?.hubId).toBe("h2"));
		await vi.waitFor(() => expect(current?.stage.kind).toBe("ready"));
		expect(current?.boxLabel).toBe("Dure");
		flow
			.render(current!)
			.querySelector<HTMLButtonElement>(".folder-browser__choose")
			?.click();
		expect(choose).toHaveBeenCalledWith("h2", "/Users/h2");
	});

	it("ignores an older response after the same host is reopened", async () => {
		let current: FolderBrowserScreen | undefined;
		const pending: Array<
			(value: Awaited<ReturnType<FolderBrowserFlowPorts["browse"]>>) => void
		> = [];
		const flow = createFolderBrowserFlow({
			browse: () =>
				new Promise((resolve) => {
					pending.push(resolve);
				}),
			create: vi.fn(),
			close: vi.fn(),
			choose: vi.fn(),
			show: (screen) => {
				current = screen.kind === "folder-browser" ? screen : undefined;
			},
			remember: (screen) => {
				current = screen;
			},
			current: () => current,
			describeError: String,
		});

		flow.open(hub, [{ id: "h1", label: "mac-mini" }]);
		flow.open(hub, [{ id: "h1", label: "mac-mini" }]);
		pending[1]?.({
			ok: true,
			path: "/Users/new",
			entries: [],
			detail: null,
			code: null,
		});
		await vi.waitFor(() => expect(current?.stage.kind).toBe("ready"));
		pending[0]?.({
			ok: true,
			path: "/Users/old",
			entries: [],
			detail: null,
			code: null,
		});
		await Promise.resolve();

		expect(
			current?.stage.kind === "ready" ? current.stage.path : undefined,
		).toBe("/Users/new");
	});

	it.each([
		{
			code: "invalid_folder_name",
			detail: "what the computer says",
			said: "That folder name can't be used on mac-mini. Choose another one.",
		},
		{
			code: "folder_unavailable",
			detail: "what the computer says",
			said: "what the computer says",
		},
	])("keeps the typed name and says why: $code", async ({ code, detail, said }) => {
		let current: FolderBrowserScreen | undefined;
		const keep = (screen: FolderBrowserScreen) => {
			current = screen;
		};
		const flow = createFolderBrowserFlow({
			browse: async () => ({
				ok: true,
				path: "C:\\Users\\me",
				entries: [],
				detail: null,
				code: null,
			}),
			create: async () => ({ ok: false, path: null, entries: [], detail, code }),
			close: vi.fn(),
			choose: vi.fn(),
			show: keep,
			remember: keep,
			current: () => current,
			describeError: (error) => (error as Error).message,
		});
		flow.open(hub, [{ id: "h1", label: "mac-mini" }]);
		await vi.waitFor(() => expect(current?.stage.kind).toBe("ready"));
		keep({ ...current!, create: { name: "work:new", busy: false } });
		flow
			.render(current!)
			.querySelector<HTMLButtonElement>(".folder-create__button--primary")
			?.click();
		await vi.waitFor(() => expect(current?.create?.error).toBe(said));
		expect(current?.create).toMatchObject({ name: "work:new", busy: false });
	});
});
