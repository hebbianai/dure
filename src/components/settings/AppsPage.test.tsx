// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AppsPage } from "@/components/settings/AppsPage";
import { TooltipProvider } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import { mailSupported } from "@/lib/ipc/mailConnections";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const { invoke, open } = vi.hoisted(() => ({ invoke: vi.fn(), open: vi.fn() }));
vi.mock("@tauri-apps/api/core", async original => ({ ...await original<object>(), invoke }));
vi.mock("@/lib/platform/externalOpen", () => ({ openExternalUrl: open }));

const mail = { id: "a".repeat(32), name: "Work", address: "work@example.org", projectIds: ["studio"], needsSignIn: false, temporary: false, removing: false };
const route = testDureBackendRouteAuthority("qa-backend", "qa-generation");
const action = vi.fn();
let connections: typeof mail[];
function show() {
	render(<TooltipProvider><AppsPage /></TooltipProvider>);
}
const press = (key: string) => fireEvent.click(screen.getByRole("button", { name: t(key) }));

beforeEach(() => {
	connections = [mail];
	invoke.mockImplementation(async (command, args) => {
		if (command === "mail_connections") return { connections };
		if (command === "dure_backend_route_assert") return route;
		if (command === "dure_backend_request") return {
			schemaVersion: 1, backendId: route.backend.id, backendGeneration: route.backend.generation, routeAuthority: route,
			result: { schemaVersion: 1, complete: true, projects: [
				{ id: "studio", displayName: "Studio" }, { id: "garden", displayName: "Garden" },
				{ id: "bad project", displayName: "Invalid" },
			] },
		};
		return action(command, args);
	});
});
afterEach(() => { cleanup(); vi.resetAllMocks(); });

describe("Apps › Mail", () => {
	it("requires explicit native support", async () => {
		invoke.mockRejectedValueOnce("unknown command").mockResolvedValueOnce("true").mockResolvedValueOnce(true);
		expect(await mailSupported()).toBe(false);
		expect(await mailSupported()).toBe(false);
		expect(await mailSupported()).toBe(true);
		expect(invoke).toHaveBeenCalledWith("mail_supported");
	});

	it("opens desktop setup and leaves project access empty after the file picker and browser sign-in", async () => {
		connections = [];
		show();
		await screen.findByText(t("settings.mail.setup"));
		expect(screen.queryByText(t("settings.mail.another"))).toBeNull();
		press("settings.mail.openSetup");
		expect(open).toHaveBeenCalledWith(expect.stringContaining("clientType=desktop&isAgent=true"));
		action.mockResolvedValueOnce(null);
		press("settings.mail.chooseFile");
		await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
		expect(action).toHaveBeenCalledWith("mail_connect", { name: null });
		fireEvent.change(screen.getByRole("textbox"), { target: { value: " Work " } });
		action.mockResolvedValueOnce({ connections: [{ ...mail, projectIds: [] }] });
		press("settings.mail.chooseFile");
		await screen.findByText(t("settings.mail.none"));
		expect(action).toHaveBeenLastCalledWith("mail_connect", { name: "Work" });
		expect(action).toHaveBeenCalledTimes(2);
		expect(screen.getByText(t("settings.mail.another"))).toBeTruthy();
	});

	it("requires consent for the named local project and mailbox before changing the grant", async () => {
		show();
		await screen.findByText("Studio");
		expect(invoke).toHaveBeenCalledWith("dure_backend_request", expect.objectContaining({
			operation: "projects.list", route: { kind: "exact", authority: route },
		}));
		fireEvent.keyDown(screen.getByRole("button", { name: t("settings.mail.add") }), { key: "Enter" });
		const item = await screen.findByRole("menuitem", { name: "Garden" });
		expect(screen.getAllByRole("menuitem")).toHaveLength(1);
		fireEvent.click(item);
		const confirm = await screen.findByRole("alertdialog");
		expect(confirm.textContent).toContain(t("settings.mail.grant", { project: "Garden", address: mail.address }));
		expect(action).not.toHaveBeenCalled();
		action.mockResolvedValueOnce({ connections: [{ ...mail, projectIds: ["studio", "garden"] }] });
		fireEvent.click(within(confirm).getByRole("button", { name: t("settings.mail.add") }));
		await screen.findByText("Garden");
		expect(action).toHaveBeenCalledWith("mail_project", { id: mail.id, projectId: "garden", allow: true });
		action.mockResolvedValueOnce({ connections: [mail] });
		fireEvent.click(screen.getByRole("button", { name: t("settings.mail.remove", { project: "Garden" }) }));
		await waitFor(() => expect(screen.queryByText("Garden")).toBeNull());
		expect(action).toHaveBeenLastCalledWith("mail_project", { id: mail.id, projectId: "garden", allow: false });
	});

	it("keeps projects visible when sign-in lapses and drops raw errors", async () => {
		connections = [{ ...mail, name: mail.address, needsSignIn: true, temporary: true }];
		show();
		await screen.findByText("Studio");
		expect(screen.getAllByText(mail.address)).toHaveLength(1);
		expect(screen.getByText(t("settings.mail.ended"))).toBeTruthy();
		expect(screen.getByText(t("settings.mail.temporary"))).toBeTruthy();
		action.mockRejectedValueOnce("private diagnostic");
		press("agents.signIn.again");
		expect((await screen.findByRole("alert")).textContent).toBe(t("settings.mail.unavailable"));
		expect(action).toHaveBeenCalledWith("mail_reconnect", { id: mail.id });
	});

	it("asks once in place to disconnect and respects cancel", async () => {
		show();
		await screen.findByText("Studio");
		press("settings.mail.disconnect");
		expect(screen.getByRole("alertdialog").textContent).toContain("Studio");
		expect(screen.getByRole("alertdialog").textContent).toContain(t("settings.mail.revoke"));
		press("common.cancel");
		expect(action).not.toHaveBeenCalled();
		press("settings.mail.disconnect");
		action.mockResolvedValueOnce({ connections: [] });
		fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: t("settings.mail.disconnect") }));
		await screen.findByText(t("settings.mail.setup"));
		expect(action).toHaveBeenCalledWith("mail_disconnect", { id: mail.id });
	});

	it("only retries removal once access has been stopped", async () => {
		connections = [{ ...mail, needsSignIn: true, removing: true }];
		show();
		await screen.findByText(t("settings.mail.removing"));
		expect(screen.queryByText(t("agents.signIn.again"))).toBeNull();
		expect(screen.queryByText(t("settings.mail.add"))).toBeNull();
		action.mockResolvedValueOnce({ connections: [] });
		press("common.retry");
		await screen.findByText(t("settings.mail.setup"));
		expect(action).toHaveBeenCalledWith("mail_disconnect", { id: mail.id });
	});

	it("never offers projects from a remote route, even when the profile is called local", async () => {
		const { target } = testDureBackendRouteAuthority("other", "other-generation", "server");
		invoke.mockResolvedValueOnce({ connections }).mockResolvedValueOnce({ ...route, target });
		show();
		await screen.findByText(t("settings.mail.projectsFailed"));
		expect(screen.queryByText(t("settings.mail.add"))).toBeNull();
		expect(invoke).not.toHaveBeenCalledWith("dure_backend_request", expect.anything());
		press("common.retry");
		await screen.findByText("Studio");
		expect(invoke.mock.calls.filter(([name]) => name === "mail_connections")).toHaveLength(1);
	});
});
