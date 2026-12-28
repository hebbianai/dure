// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CloudUses } from "@/components/settings/CloudUses";
import { t } from "@/lib/i18n";

const ipc = vi.hoisted(() => ({
	grants: vi.fn(async (): Promise<unknown[]> => []),
	takeBack: vi.fn(async (_repository: string) => {}),
	toast: vi.fn(),
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	backendSupports: vi.fn(async () => true),
}));
vi.mock("@/lib/ipc/dureCloudUse", () => ({
	cloudUseGrants: ipc.grants,
	takeBackCloudUse: ipc.takeBack,
}));
vi.mock("@/lib/workspace/window/windows", async (original) => ({
	...(await original<typeof import("@/lib/workspace/window/windows")>()),
	isMainWindow: () => true,
}));
vi.mock("@/lib/toast", async (original) => ({
	...(await original<typeof import("@/lib/toast")>()),
	showErrorToast: ipc.toast,
}));

beforeEach(() => void vi.clearAllMocks());
afterEach(cleanup);

it("shows nothing where the person chose it for none", async () => {
	const view = render(<CloudUses />);
	await act(async () => undefined);
	expect(ipc.grants).toHaveBeenCalled();
	expect(view.container.textContent).toBe("");
});

it("names each repository's clouds and turns it off, or keeps it when that fails", async () => {
	ipc.grants.mockResolvedValueOnce([
		{ repository: "sample/repo", clouds: ["codex", "claude"], atMs: 1 },
		{ repository: "sample/other", clouds: ["codex"], atMs: 1 },
	]);
	const view = render(<CloudUses />);
	const off = await screen.findByRole("button", { name: `${t("settings.backends.messages.turnOff")}: sample/repo` });
	expect(view.container.textContent).toContain("Codex Cloud");
	expect(view.container.textContent).toContain(t("settings.cloudUse.claude"));
	expect(view.container.textContent).toContain(t("settings.cloudUse.desc"));
	const press = () => act(async () => void fireEvent.click(off));
	ipc.takeBack.mockRejectedValueOnce(new Error("Disk full"));
	await press();
	expect(ipc.toast).toHaveBeenCalledWith(expect.stringContaining("Disk full"));
	expect(view.container.textContent).toContain("sample/repo");
	await press();
	expect(ipc.takeBack).toHaveBeenLastCalledWith("sample/repo");
	expect(view.container.textContent).not.toContain("sample/repo");
	expect(view.container.textContent).toContain("sample/other");
});
