// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ changed: vi.fn(), keeps: vi.fn(), list: vi.fn(), add: vi.fn(), replace: vi.fn(), forget: vi.fn() }));
vi.mock("@/lib/ipc/backendWorkspace", async (original) => ({
	...(await original<typeof import("@/lib/ipc/backendWorkspace")>()),
	keepsSecretsHere: mocks.keeps,
}));
vi.mock("@/lib/ipc/keptValues", async (original) => ({
	...(await original<typeof import("@/lib/ipc/keptValues")>()),
	keptValues: mocks.list,
	onKeptValuesChanged: mocks.changed,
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
	mocks.changed.mockResolvedValue(() => {});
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
		const server = { user: "deploy", host: "stage", port: 22 };
		useStore.setState({ sshHosts: [{ ...server, name: "Staging", id: "staging", auth: "auto" }] });
		const value = { ...token, server, computer: "deploy@stage:22", project: "/srv/atlas" };
		mocks.keeps.mockResolvedValue(false);
		mocks.list.mockResolvedValue({ taken: true, values: [value] });
		mocks.forget.mockResolvedValue({ taken: true, left: 1 });
		render(<KeptValuesSection />);
		await screen.findByText("Release token");
		press("settings.privacy.kept.forget");
		expect(screen.getByRole("alertdialog").textContent).toContain("Staging");
		mocks.list.mockResolvedValue({ taken: true, values: [{ ...value, removing: true, localDeleted: true, pendingUntilMs }] });
		press("settings.privacy.kept.forget");
		await screen.findByRole("button", { name: t("team.secret.takeBack") });
		cleanup();
		render(<KeptValuesSection />);
		await screen.findByRole("button", { name: t("team.secret.takeBack") });
		expect(document.body.textContent).toContain(`atlas · ${t("settings.privacy.kept.loginOnServer", { login: "deploy", server: "Staging" })}`);
		expect(document.body.textContent).not.toContain(t("settings.privacy.kept.notRemoved"));
		expect(screen.getByRole("status").textContent).toBe(t("settings.privacy.kept.pending", { server: "Staging", time: untilTime(pendingUntilMs) }));
		mocks.forget.mockResolvedValue({ taken: true, left: 0 });
		mocks.list.mockResolvedValue({ taken: true, values: [] });
		press("team.secret.takeBack");
		await waitFor(() => expect(screen.queryByText("Release token")).toBeNull());
		expect(mocks.forget).toHaveBeenCalledTimes(2);
	});

	it("shows only the last possible use once the server profile is gone", async () => {
		const pendingUntilMs = Date.now() + 3_600_000;
		mocks.list.mockResolvedValue({ taken: true, values: [{ ...token, computer: "deploy@other:22",
			server: { host: "other", user: "deploy", port: 22 }, removing: true, localDeleted: true, pendingUntilMs, profileGone: true }] });
		render(<KeptValuesSection />);
		expect((await screen.findByRole("status")).textContent).toBe(t("settings.privacy.kept.pending", {
			server: "other", time: untilTime(pendingUntilMs),
		}));
		expect(screen.queryByRole("button", { name: t("team.secret.takeBack") })).toBeNull();
		expect(screen.queryByRole("button", { name: t("common.retry") })).toBeNull();
	});

	it("shows local deletion right away and lets another row be forgotten while the server is offline", async () => {
		useStore.setState({ sshHosts: [{ user: "deploy", host: "stage", port: 22, name: "Staging", id: "staging", auth: "auto" }] });
		const other = { ...token, id: "b", label: "Other" };
		const saved = { ...token, computer: "deploy@stage:22", server: { user: "deploy", host: "stage", port: 22 } };
		mocks.list.mockResolvedValue({ taken: true, values: [saved, other] });
		let finish!: () => void;
		mocks.forget.mockImplementationOnce(() => new Promise((resolve) => { finish = () => resolve({ taken: true, left: 1 }); }))
			.mockResolvedValue({ taken: true, left: 0 });
		render(<KeptValuesSection />);
		await screen.findByText("Release token");
		const forget = () => screen.getAllByRole("button", { name: t("settings.privacy.kept.forget") })[0];
		fireEvent.click(forget());
		fireEvent.click(forget());
		expect(mocks.forget).toHaveBeenCalledWith(token.id);
		expect((screen.getByRole("button", { name: t("common.add") }) as HTMLButtonElement).disabled).toBe(false);
		const pending = { ...saved, removing: true, pendingUntilMs: Date.now() + 9_000, localDeleted: true };
		mocks.list.mockResolvedValue({ taken: true, values: [pending, other] });
		await act(async () => mocks.changed.mock.calls[0][0]());
		expect(screen.getByRole("status").textContent).toContain("Staging");
		fireEvent.click(forget());
		fireEvent.click(forget());
		expect(mocks.forget).toHaveBeenCalledWith(other.id);
		await act(async () => finish());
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
