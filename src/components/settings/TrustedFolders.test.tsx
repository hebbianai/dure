// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TrustedFolders } from "@/components/settings/TrustedFolders";
import { t } from "@/lib/i18n";
import type { FolderTrustGrant } from "@/lib/ipc/dureFolderQuestions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";

const ipc = vi.hoisted(() => ({
	given: vi.fn(async (): Promise<unknown[]> => []),
	onServer: vi.fn(async (_profileId: string): Promise<unknown[] | null> => null),
	profiles: [] as { id: string; kind: string; target: { source: string } }[],
	takeBack: vi.fn(async (_grant: unknown, _server?: string, _replace?: boolean) => undefined),
	main: true,
}));
const errors = vi.hoisted(() => ({ show: vi.fn() }));
vi.mock("@/lib/toast", async (original) => ({
	...(await original<typeof import("@/lib/toast")>()),
	showErrorToast: errors.show,
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	backendSupports: vi.fn(async () => true),
}));
vi.mock("@/lib/ipc/dureFolderQuestions", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureFolderQuestions")>()),
	folderTrustGiven: ipc.given,
	serverFolderTrustGiven: ipc.onServer,
	takeBackFolderTrust: ipc.takeBack,
}));
vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureBackendProfiles")>()),
	listDureBackendProfilesIfAny: async () => ipc.profiles,
}));
vi.mock("@/lib/workspace/window/windows", async (original) => ({
	...(await original<typeof import("@/lib/workspace/window/windows")>()),
	isMainWindow: () => ipc.main,
}));

const grant: FolderTrustGrant = {
	folder: "/work/cedar",
	provider: "claude",
	account: null,
	answeredOn: "window",
	atMs: 1_790_000_000_000,
};

beforeEach(() => {
	vi.clearAllMocks();
	ipc.main = true;
	ipc.profiles = [];
});
afterEach(cleanup);

describe("the folders the person trusted", () => {
	it("shows nothing where there are none", async () => {
		const view = render(<TrustedFolders />);
		await act(async () => undefined);
		expect(ipc.given).toHaveBeenCalled();
		expect(view.container.textContent).toBe("");
	});

	it("names each answer and takes back the one chosen", async () => {
		ipc.given.mockResolvedValueOnce([grant]);
		const view = render(<TrustedFolders />);
		const back = await screen.findByRole("button", {
			name: t("settings.trustedFolders.takeBackFolder", { folder: grant.folder }),
		});
		const text = view.container.textContent ?? "";
		for (const said of [grant.folder, "Claude", t("agents.folderTrust.ownLogin")])
			expect(text).toContain(said);
		await act(async () => fireEvent.click(back));
		expect(ipc.takeBack).toHaveBeenCalledWith(grant, undefined, false);
		expect(view.container.textContent).toBe("");
	});

	it("says that Codex's accounts share an answer for the person's own login", async () => {
		const shared = t("settings.trustedFolders.codexOwnLogin");
		ipc.given.mockResolvedValueOnce([{ ...grant, provider: "codex" }]);
		const view = render(<TrustedFolders />);
		await waitFor(() => expect(view.container.textContent).toContain(shared));
		view.unmount();
		ipc.given.mockResolvedValueOnce([{ ...grant, provider: "codex", account: "codex-work" }]);
		const account = render(<TrustedFolders />);
		await waitFor(() => expect(account.container.textContent).toContain("codex-work"));
		expect(account.container.textContent).not.toContain(shared);
	});

	it("says which phone an answer came from", async () => {
		const phone = { name: "Dev's phone", deviceId: "device-1" };
		ipc.given.mockResolvedValueOnce([{ ...grant, phone }]);
		const view = render(<TrustedFolders />);
		await waitFor(() => expect(view.container.textContent).toContain(phone.name));
	});

	it("offers Take back only in the main window, which alone may", async () => {
		ipc.main = false;
		ipc.given.mockResolvedValueOnce([grant]);
		render(<TrustedFolders />);
		await waitFor(() => expect(document.querySelector("code")?.textContent).toBe(grant.folder));
		expect(screen.queryByRole("button")).toBeNull();
	});

	it("lists a server's under its name, takes one back there, and names a server it couldn't read", async () => {
		const quiet = vi.spyOn(console, "error").mockImplementation(() => {});
		ipc.profiles = ["build-box", "old-box", "off-box"].map((id) => ({
			id,
			kind: "ssh",
			target: { source: "ssh" },
		}));
		ipc.onServer.mockImplementation(async (id) => {
			if (id === "off-box") throw { code: "backend_transport_timeout", message: "timed out" };
			return id === "build-box" ? [grant] : null;
		});
		const view = render(<TrustedFolders />);
		const label = t("settings.trustedFolders.takeBackFolder", { folder: grant.folder });
		const back = await screen.findByRole("button", { name: `${label}: build-box` });
		const unread = t("settings.trustedFolders.unread", { server: "off-box" });
		await waitFor(() => expect(view.container.textContent).toContain(unread));
		const headings = () => screen.getAllByRole("heading", { level: 4 }).map((it) => it.textContent);
		expect(headings()).toEqual(["build-box", "off-box"]);
		ipc.takeBack.mockRejectedValueOnce({ code: "server_id_shared", message: "" });
		await act(async () => fireEvent.click(back));
		const page = t("settings.nav.servers");
		expect(errors.show).toHaveBeenCalledWith(
			t("settings.mobile.answers.serverId", { server: "build-box", page }),
		);
		// The order of Settings → Servers: those that need the person first.
		const off = { profileId: "off-box", kind: "unreachable" };
		const fine = { profileId: "build-box", kind: "current" };
		act(() => useBackendCompatibilityStore.setState({ backends: [fine, off] as never }));
		expect(headings()).toEqual(["off-box", "build-box"]);
		ipc.onServer.mockImplementation(async (id) => (id === "build-box" ? [grant] : []));
		const again = screen.getByRole("button", { name: `${t("common.retry")}: off-box` });
		await act(async () => fireEvent.click(again));
		await waitFor(() => expect(headings()).toEqual(["build-box"]));
		ipc.onServer.mockImplementation(async () => []);
		await act(async () => fireEvent.click(back));
		expect(ipc.takeBack).toHaveBeenCalledWith(grant, "build-box", false);
		await waitFor(() => expect(view.container.textContent).toBe(""));
		quiet.mockRestore();
	});

	it("asks before it replaces the app that a server goes by", async () => {
		ipc.profiles = [{ id: "build-box", kind: "ssh", target: { source: "ssh" } }];
		ipc.onServer.mockResolvedValue([grant]);
		render(<TrustedFolders />);
		const label = t("settings.trustedFolders.takeBackFolder", { folder: grant.folder });
		const back = await screen.findByRole("button", { name: `${label}: build-box` });
		ipc.takeBack.mockRejectedValueOnce({ code: "folder_trust_other_app", message: "" });
		vi.useFakeTimers();
		try {
			await act(async () => fireEvent.click(back));
			const asked = t("settings.mobile.answers.otherAppReplace", { server: "build-box" });
			expect(screen.getByRole("status").textContent).toBe(asked);
			const replace = screen.getByRole("button", { name: t("settings.trustedFolders.replace") });
			// The second press of a double click.
			await act(async () => fireEvent.click(replace, { detail: 2 }));
			expect(ipc.takeBack).toHaveBeenCalledOnce();
			await act(() => vi.advanceTimersByTimeAsync(600));
			fireEvent.pointerDown(replace);
			await act(async () => fireEvent.click(replace, { detail: 1 }));
			expect(ipc.takeBack).toHaveBeenLastCalledWith(grant, "build-box", true);
		} finally {
			vi.useRealTimers();
		}
	});
});
