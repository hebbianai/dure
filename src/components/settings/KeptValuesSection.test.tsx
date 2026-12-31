// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ keeps: vi.fn(), list: vi.fn(), add: vi.fn(), replace: vi.fn(), forget: vi.fn() }));
vi.mock("@/lib/ipc/backendWorkspace", async (original) => ({
	...(await original<typeof import("@/lib/ipc/backendWorkspace")>()),
	keepsSecretsHere: mocks.keeps,
}));
vi.mock("@/lib/ipc/keptValues", async (original) => ({
	...(await original<typeof import("@/lib/ipc/keptValues")>()),
	keptValues: mocks.list,
	addKept: mocks.add,
	replaceKept: mocks.replace,
	forgetKept: mocks.forget,
}));

import { KeptValuesSection } from "@/components/settings/KeptValuesSection";
import { untilTime } from "@/components/team/SecretLifetime";
import { t } from "@/lib/i18n";
import type { KeptValue } from "@/lib/team/teamModel";
import { useStore } from "@/store";

const MARKER = "mk-4625-a1b2c3d4e5";
const token: KeptValue = { id: "a".repeat(32), label: "Release token", project: "/work/site/.git" };
const press = (key: string) => fireEvent.click(screen.getByRole("button", { name: t(key) }));

beforeEach(() => {
	mocks.keeps.mockResolvedValue(true);
	mocks.list.mockResolvedValue({ taken: true, values: [token] });
	useStore.setState({ projects: [{ id: "p", name: "site", kind: "local", path: "/work/site", isRepo: true }] });
});
afterEach(() => { cleanup(); vi.resetAllMocks(); });

describe("Settings › Kept passwords and keys (#4625)", () => {
	it("forgets after the person confirms, and says once where to revoke the key", async () => {
		render(<KeptValuesSection />);
		expect(await screen.findByText("Release token")).toBeTruthy();
		press("settings.privacy.kept.forget");
		expect(mocks.forget).not.toHaveBeenCalled();
		mocks.forget.mockResolvedValue({ taken: true, left: 0 });
		mocks.list.mockResolvedValue({ taken: true, values: [] });
		press("settings.privacy.kept.forget");
		expect(await screen.findByText(t("settings.privacy.kept.forgotten"))).toBeTruthy();
		await waitFor(() => expect(screen.queryByText("Release token")).toBeNull());
	});

	it("keeps a row that couldn't be removed, with Try again", async () => {
		mocks.list.mockResolvedValue({ taken: true, values: [{ ...token, removing: true }] });
		render(<KeptValuesSection />);
		expect(await screen.findByText(new RegExp(t("settings.privacy.kept.notRemoved")))).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("settings.privacy.kept.replace") })).toBeNull();
		mocks.forget.mockResolvedValue({ taken: true, left: 1 });
		press("common.retry");
		await waitFor(() => expect(mocks.forget).toHaveBeenCalledWith(token.id));
		expect(screen.queryByText(t("settings.privacy.kept.forgotten"))).toBeNull();
	});

	it("keeps the verified login, project and possible remote expiry on a retry after reopening", async () => {
		const pendingUntilMs = Date.now() + 3_600_000;
		const value = { ...token, computer: "deploy@stage:22", project: "/srv/atlas" };
		mocks.keeps.mockResolvedValue(false);
		mocks.list.mockResolvedValue({ taken: true, values: [value] });
		mocks.forget.mockResolvedValue({ taken: true, left: 1 });
		render(<KeptValuesSection />);
		await screen.findByText("Release token");
		press("settings.privacy.kept.forget");
		expect(screen.getByRole("alertdialog").textContent).toContain(value.computer);
		mocks.list.mockResolvedValue({ taken: true, values: [{ ...value, removing: true, pendingUntilMs }] });
		press("settings.privacy.kept.forget");
		await screen.findByRole("button", { name: t("common.retry") });
		cleanup();
		render(<KeptValuesSection />);
		await screen.findByRole("button", { name: t("common.retry") });
		expect(document.body.textContent).toContain("/srv/atlas · deploy@stage:22");
		expect(document.body.textContent).toContain(t("team.secret.serverPending", { time: untilTime(pendingUntilMs) }));
		mocks.forget.mockResolvedValue({ taken: true, left: 0 });
		mocks.list.mockResolvedValue({ taken: true, values: [] });
		press("common.retry");
		await waitFor(() => expect(screen.queryByText("Release token")).toBeNull());
		expect(mocks.forget).toHaveBeenCalledTimes(2);
	});

	it("replaces a value and adds one ahead, without keeping either on the page", async () => {
		mocks.replace.mockResolvedValue({ taken: true, left: 0 });
		mocks.add.mockResolvedValue({ taken: true });
		render(<KeptValuesSection />);
		await screen.findByText("Release token");
		press("settings.privacy.kept.replace");
		fireEvent.change(screen.getByLabelText(t("team.secret.value")), { target: { value: MARKER } });
		const [, submit] = screen.getAllByRole("button", { name: t("settings.privacy.kept.replace") });
		fireEvent.click(submit);
		await waitFor(() => expect(mocks.replace).toHaveBeenCalledWith(token.id, MARKER));
		await waitFor(() => expect(screen.queryByLabelText(t("team.secret.value"))).toBeNull());
		press("common.add");
		fireEvent.change(screen.getByLabelText(t("common.name")), { target: { value: "Test token" } });
		fireEvent.change(screen.getByLabelText(t("team.secret.value")), { target: { value: MARKER } });
		press("settings.privacy.kept.save");
		await waitFor(() => expect(mocks.add).toHaveBeenCalledWith("/work/site", "Test token", MARKER));
		expect(document.body.innerHTML).not.toContain(MARKER);
	});

	it("isn't there on an older backend, unless something is still kept", async () => {
		mocks.keeps.mockResolvedValue(false);
		mocks.list.mockResolvedValue({ taken: true, values: [] });
		const { container, unmount } = render(<KeptValuesSection />);
		await waitFor(() => expect(mocks.keeps).toHaveBeenCalled());
		expect(container.innerHTML).toBe("");
		unmount();
		mocks.list.mockResolvedValue({ taken: true, values: [token] });
		render(<KeptValuesSection />);
		expect(await screen.findByRole("button", { name: t("settings.privacy.kept.forget") })).toBeTruthy();
		expect(screen.queryByRole("button", { name: t("common.add") })).toBeNull();
	});
});
