// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CloudPushes } from "@/components/settings/CloudPushes";
import { t } from "@/lib/i18n";

const ipc = vi.hoisted(() => ({
	grants: vi.fn(async (): Promise<unknown[]> => []),
	allow: vi.fn(async (_repository: string, _seenBy: string) => {}),
	takeBack: vi.fn(async (_repository: string) => {}),
	toast: vi.fn(),
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	backendSupports: vi.fn(async () => true),
}));
vi.mock("@/lib/ipc/dureCloudPush", () => ({
	cloudPushGrants: ipc.grants,
	allowCloudPush: ipc.allow,
	takeBackCloudPush: ipc.takeBack,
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

it("shows nothing where the person allowed none", async () => {
	const view = render(<CloudPushes />);
	await act(async () => undefined);
	expect(ipc.grants).toHaveBeenCalled();
	expect(view.container.textContent).toBe("");
});

it("turns one repository off and on again, and stays as it was when that fails", async () => {
	ipc.grants.mockResolvedValueOnce([
		{ repository: "sample/repo", seenBy: "internal", atMs: 1_790_000_000_000 },
		{ repository: "sample/other", seenBy: "public", atMs: 1_790_000_000_000 },
	]);
	render(<CloudPushes />);
	const toggle = await screen.findByRole("switch", { name: /sample\/repo/ });
	const press = () => act(async () => void fireEvent.click(toggle));
	expect(toggle.getAttribute("aria-checked")).toBe("true");
	// The yes for a company's own ends once others may see it.
	expect(screen.getAllByText(new RegExp(t("settings.cloudPush.companyOnly")))).toHaveLength(1);
	ipc.takeBack.mockRejectedValueOnce(new Error("Disk full"));
	await press();
	expect(ipc.toast).toHaveBeenCalledWith(expect.stringContaining("Disk full"));
	expect(toggle.getAttribute("aria-checked")).toBe("true");
	await press();
	expect(ipc.takeBack).toHaveBeenLastCalledWith("sample/repo");
	expect(toggle.getAttribute("aria-checked")).toBe("false");
	await press();
	expect(ipc.allow).toHaveBeenCalledWith("sample/repo", "internal");
	expect(toggle.getAttribute("aria-checked")).toBe("true");
});
