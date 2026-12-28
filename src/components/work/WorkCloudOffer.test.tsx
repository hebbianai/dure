// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type { StartedNewAgent } from "@/lib/work/newAgentDraft";

const app = vi.hoisted(() => ({
	ask: vi.fn(),
	allow: vi.fn(),
	decline: vi.fn(),
	toast: vi.fn(),
	supports: vi.fn(),
	main: true,
}));
vi.mock("@/lib/work/cloudPlace", async (original) => ({ ...(await original<object>()), askCloudOffer: app.ask }));
vi.mock("@/lib/ipc/dureCloudUse", () => ({ allowCloudUse: app.allow, declineCloudUse: app.decline }));
vi.mock("@/lib/ipc", async (original) => ({ ...(await original<object>()), backendSupports: app.supports }));
vi.mock("@/lib/toast", async (original) => ({ ...(await original<object>()), showErrorToast: app.toast }));
vi.mock("@/lib/workspace/window/windows", async (original) => ({ ...(await original<object>()), isMainWindow: () => app.main }));

import { WorkCloudOffer } from "./WorkCloudOffer";

const body = { idempotencyKey: "start" };
const started = (provider: "codex" | "claude" = "codex") =>
	({ requestId: "start", cloudOffer: { provider, body } }) as unknown as StartedNewAgent;
async function show(of = started()) {
	const view = render(<WorkCloudOffer started={of} />);
	await act(async () => undefined);
	return view.container;
}
const press = (name: string) => act(async () => void fireEvent.click(screen.getByRole("button", { name })));
const always = t("work.place.always", { repository: "owner/name" });

beforeEach(() => {
	app.main = true;
	app.supports.mockResolvedValue(true);
	app.ask.mockResolvedValue({ repository: "owner/name", also: false });
	app.allow.mockResolvedValue(undefined);
	app.decline.mockResolvedValue(undefined);
});
afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

it("asks for the cloud it names, and keeps a yes for that one only", async () => {
	const shown = await show();
	expect(app.ask).toHaveBeenCalledWith(body);
	expect(shown.textContent).toContain(t("work.place.offer", { repository: "owner/name", cloud: "Codex Cloud" }));
	await press(always);
	expect(app.allow).toHaveBeenCalledWith("owner/name", ["codex"]);
	expect(app.decline).not.toHaveBeenCalled();
	// What the yes changes, with nothing left to press.
	expect(shown.textContent).toBe(t("work.place.offerKept", { repository: "owner/name", cloud: "Codex Cloud" }));
	expect(screen.queryByRole("button")).toBeNull();
});

it("asks about another cloud beside one that has the yes, and not again", async () => {
	app.ask.mockResolvedValue({ repository: "owner/name", also: true });
	const shown = await show(started("claude"));
	const cloud = t("settings.cloudUse.claude");
	expect(shown.textContent).toContain(t("work.place.offerAlso", { repository: "owner/name", cloud }));
	await press(t("work.place.offerDismiss"));
	expect(app.decline).toHaveBeenCalledWith("owner/name", ["claude"]);
	expect(app.allow).not.toHaveBeenCalled();
	// A no leaves no line.
	expect(shown.textContent).toBe("");
});

it("stays open when the answer can't be kept", async () => {
	app.allow.mockRejectedValue(new Error("Disk full"));
	const shown = await show();
	await press(always);
	expect(app.toast).toHaveBeenCalledWith(expect.stringContaining("Disk full"));
	expect(shown.textContent).toContain(t("work.place.offer", { repository: "owner/name", cloud: "Codex Cloud" }));
	expect(screen.getAllByRole("button")).toHaveLength(2);
});

it("asks nothing where no answer can be kept or none is wanted", async () => {
	app.ask.mockResolvedValueOnce(undefined);
	expect((await show()).textContent).toBe("");
	app.ask.mockClear();
	app.main = false;
	expect((await show()).textContent).toBe("");
	app.main = true;
	app.supports.mockResolvedValue(false);
	expect((await show()).textContent).toBe("");
	expect((await show({ requestId: "start" } as StartedNewAgent)).textContent).toBe("");
	expect(app.ask).not.toHaveBeenCalled();
});
