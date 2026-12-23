// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TrustedFolders } from "@/components/settings/TrustedFolders";
import { t } from "@/lib/i18n";
import type { FolderTrustGrant } from "@/lib/ipc/dureFolderQuestions";

const ipc = vi.hoisted(() => ({
	given: vi.fn(async (): Promise<unknown[]> => []),
	takeBack: vi.fn(async (_grant: unknown) => undefined),
	main: true,
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	backendSupports: vi.fn(async () => true),
}));
vi.mock("@/lib/ipc/dureFolderQuestions", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureFolderQuestions")>()),
	folderTrustGiven: ipc.given,
	takeBackFolderTrust: ipc.takeBack,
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
		expect(ipc.takeBack).toHaveBeenCalledWith(grant);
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
});
