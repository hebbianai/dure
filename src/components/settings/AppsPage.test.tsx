// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AppsPage } from "@/components/settings/AppsPage";
import { TooltipProvider } from "@/components/ui/tooltip";
import { listOf, t } from "@/lib/i18n";
import { mailProjectOptions, mailSupported } from "@/lib/ipc/mailConnections";

const { invoke, open, listen } = vi.hoisted(() => ({ invoke: vi.fn(), open: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));
vi.mock("@tauri-apps/api/core", async original => ({ ...await original<object>(), invoke }));
vi.mock("@/lib/platform/externalOpen", () => ({ openExternalUrl: open }));

const studio = { id: "studio", scopeId: "personal", rootId: "desk", repositoryId: "art" };
const garden = { id: "garden", scopeId: "personal", rootId: "home", repositoryId: "trees" };
const local = { complete: true, projects: [{ project: studio, name: "Studio" }, { project: garden, name: "Garden" }] };
const mail = { id: "a".repeat(32), name: "Work", address: "work@example.org", projects: [studio], needsSignIn: false, temporary: false, removing: false, unsaved: false };
const unlisten = vi.fn();
const projects = vi.fn();
const action = vi.fn();
let connections: typeof mail[];
function show() {
	render(<TooltipProvider><AppsPage /></TooltipProvider>);
}
const press = (key: string) => fireEvent.click(screen.getByRole("button", { name: t(key) }));

beforeEach(() => {
	connections = [mail];
	listen.mockResolvedValue(unlisten);
	projects.mockResolvedValue(local);
	invoke.mockImplementation(async (command, args) => {
		if (command === "mail_connections") return { connections };
		if (command === "mail_projects") return projects();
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

	it("keeps existing connections distinct from a locked store and retries the read", async () => {
		invoke.mockRejectedValueOnce("storage");
		show();
		await screen.findByText(t("settings.mail.storage"));
		expect(screen.queryByText(t("settings.mail.setup"))).toBeNull();
		press("common.retry");
		await screen.findByText("Studio");
		expect(action).not.toHaveBeenCalled();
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
		fireEvent.change(screen.getByRole("textbox", { name: t("settings.mail.name") }), { target: { value: " Work " } });
		action.mockResolvedValueOnce({ connections: [{ ...mail, projects: [] }] });
		press("settings.mail.chooseFile");
		await screen.findByText(t("settings.apps.none"));
		expect(action).toHaveBeenLastCalledWith("mail_connect", { name: "Work" });
		expect(action).toHaveBeenCalledTimes(2);
		expect(screen.getByText(t("settings.mail.another"))).toBeTruthy();
	});

	it("requires consent for the named local project and mailbox before changing the grant", async () => {
		show();
		await screen.findByText("Studio");
		expect(invoke).toHaveBeenCalledWith("mail_projects");
		fireEvent.keyDown(screen.getByRole("button", { name: t("settings.mail.add") }), { key: "Enter" });
		const item = await screen.findByRole("menuitem", { name: "Garden" });
		expect(screen.getAllByRole("menuitem")).toHaveLength(1);
		fireEvent.click(item);
		const confirm = await screen.findByRole("alertdialog");
		expect(screen.getByText(mail.address)).toBeTruthy();
		expect(confirm.textContent).toContain(t("settings.mail.grant", { project: "Garden", address: mail.address }));
		expect(action).not.toHaveBeenCalled();
		action.mockResolvedValueOnce({ connections: [{ ...mail, projects: [studio, garden] }] });
		fireEvent.click(within(confirm).getByRole("button", { name: t("settings.mail.add") }));
		await screen.findByText("Garden");
		expect(action).toHaveBeenCalledWith("mail_project", { id: mail.id, project: garden, allow: true });
		action.mockResolvedValueOnce({ connections: [mail] });
		fireEvent.click(screen.getByRole("button", { name: t("settings.mail.remove", { project: "Garden" }) }));
		await waitFor(() => expect(screen.queryByText("Garden")).toBeNull());
		expect(action).toHaveBeenLastCalledWith("mail_project", { id: mail.id, project: garden, allow: false });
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
		expect((await screen.findByRole("alert")).textContent).toBe(t("settings.apps.unavailable"));
		expect(action).toHaveBeenCalledWith("mail_reconnect", { id: mail.id });
	});

	it("asks once in place to disconnect and respects cancel", async () => {
		show();
		await screen.findByText("Studio");
		press("settings.mail.disconnect");
		expect(screen.getByText(mail.address)).toBeTruthy();
		expect(screen.getByRole("alertdialog").textContent).toContain("Studio");
		expect(screen.getByRole("alertdialog").textContent).toContain(t("settings.mail.revoke", { name: mail.name }));
		press("common.cancel");
		expect(action).not.toHaveBeenCalled();
		press("settings.mail.disconnect");
		action.mockResolvedValueOnce({ connections: [] });
		fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: t("settings.mail.disconnect") }));
		await screen.findByText(t("settings.mail.setup"));
		expect(action).toHaveBeenCalledWith("mail_disconnect", { id: mail.id });
	});

	it("only retries removal once access has been stopped", async () => {
		connections = [{ ...mail, projects: [], needsSignIn: true, removing: true }];
		show();
		await screen.findByText(t("settings.mail.removing"));
		expect(screen.getByText(t("settings.apps.none"))).toBeTruthy();
		expect(screen.queryByText(t("agents.signIn.again"))).toBeNull();
		expect(screen.queryByText(t("settings.mail.add"))).toBeNull();
		action.mockResolvedValueOnce({ connections: [] });
		press("settings.mail.finish");
		await screen.findByText(t("settings.mail.setup"));
		expect(action).toHaveBeenCalledWith("mail_disconnect", { id: mail.id });
	});

	it.each([true, false])("keeps Save now available and blocks new grants while saving (disconnect %s)", async removing => {
		connections = [{ ...mail, removing, unsaved: true, needsSignIn: true }];
		show();
		await screen.findByText(t("settings.apps.unsaved"));
		await screen.findByText("Studio");
		const remove = screen.queryByRole("button", { name: t("settings.mail.remove", { project: "Studio" }) });
		expect(remove === null).toBe(removing);
		expect(screen.queryByText(t("settings.mail.finish"))).toBeNull();
		expect(screen.queryByText(t("settings.mail.disconnect"))).toBeNull();
		expect(screen.queryByText(t("agents.signIn.again"))).toBeNull();
		expect(screen.queryByText(t("settings.mail.add"))).toBeNull();
		action.mockResolvedValueOnce({ connections: removing ? [] : [mail] });
		press("settings.apps.saveNow");
		if (removing) await screen.findByText(t("settings.mail.setup"));
		else await screen.findByText(t("common.saved"));
		expect(action).toHaveBeenCalledWith("mail_retry", { id: mail.id });
	});

	it("keeps account-side revocation advice visible after the mailbox disappears", async () => {
		show();
		await screen.findByText("Studio");
		press("settings.mail.disconnect");
		connections = [];
		action.mockImplementationOnce(async () => {
			listen.mock.calls[0][1]();
			return { connections, missingSignIn: true };
		});
		press("settings.mail.disconnect");
		await screen.findByText(t("settings.mail.setup"));
		expect(screen.getByRole("status").textContent).toBe(t("settings.mail.missingSignIn", { address: mail.address }));
		expect(screen.queryByText(mail.address)).toBeNull();
	});

	it("identifies the removed mailbox when other connections remain", async () => {
		const other = { ...mail, id: "b".repeat(32), name: "Other", address: "other@example.org", removing: true };
		connections = [mail, other];
		show();
		await screen.findByText(other.address);
		action.mockResolvedValueOnce({ connections: [mail], missingSignIn: true });
		press("settings.mail.finish");
		await screen.findByText(t("settings.mail.missingSignIn", { address: other.address }));
		expect(screen.getByText(mail.address)).toBeTruthy();
		expect(screen.queryByText(other.address)).toBeNull();
	});

	it("points to Work when there are no projects", async () => {
		connections = [{ ...mail, projects: [] }];
		projects.mockResolvedValue({ complete: true, projects: [] });
		show();
		await screen.findByText(t("settings.mail.noLocal", { page: t("work.title") }));
		expect(screen.queryByText(t("settings.mail.add"))).toBeNull();
	});

	it("leaves grants removable by their original identity when projects cannot load", async () => {
		projects.mockRejectedValueOnce("offline");
		show();
		await screen.findByText(t("settings.mail.projectsFailed"));
		expect(screen.queryByText(t("settings.mail.add"))).toBeNull();
		action.mockResolvedValueOnce({ connections: [{ ...mail, projects: [] }] });
		fireEvent.click(screen.getByRole("button", { name: t("settings.mail.remove", { project: "studio" }) }));
		await screen.findByText(t("settings.apps.none"));
		expect(action).toHaveBeenCalledWith("mail_project", { id: mail.id, project: studio, allow: false });
		press("common.retry");
		await screen.findByText(t("settings.mail.add"));
		expect(invoke.mock.calls.filter(([name]) => name === "mail_connections")).toHaveLength(1);
	});

	it.each(["id", "scopeId", "rootId", "repositoryId"])("matches %s even when a project is recreated", field => {
		const replaced = { ...studio, [field]: "old" };
		const choices = mailProjectOptions([replaced], local.projects);
		expect(choices[0]).toMatchObject({ project: replaced, label: replaced.id, granted: true });
		expect(choices[1]).toMatchObject({ project: studio, label: "Studio", granted: false });
	});

	it("disambiguates reused IDs and never sends the replacement identity when removing the old grant", async () => {
		const old = { ...studio, rootId: "old" };
		connections = [{ ...mail, projects: [old] }];
		projects.mockResolvedValue({ complete: true, projects: [{ project: studio, name: "studio" }] });
		show();
		await screen.findByText("studio (old)");
		fireEvent.keyDown(screen.getByRole("button", { name: t("settings.mail.add") }), { key: "Enter" });
		const replacement = await screen.findByRole("menuitem", { name: "studio (desk)" });
		fireEvent.click(replacement);
		await screen.findByRole("alertdialog");
		press("common.cancel");
		action.mockResolvedValueOnce({ connections: [{ ...mail, projects: [] }] });
		fireEvent.click(screen.getByRole("button", { name: t("settings.mail.remove", { project: "studio (old)" }) }));
		await screen.findByText(t("settings.apps.none"));
		expect(action).toHaveBeenCalledWith("mail_project", { id: mail.id, project: old, allow: false });
	});

	it("keeps a question and its error open when a server connects", async () => {
		show();
		await screen.findByText("Studio");
		press("settings.mail.disconnect");
		const dialog = screen.getByRole("alertdialog");
		action.mockRejectedValueOnce("storage");
		fireEvent.click(within(dialog).getByRole("button", { name: t("settings.mail.disconnect") }));
		const error = await screen.findByText(t("settings.mail.storage"));
		await act(async () => listen.mock.calls[0][1]({ payload: "server" }));
		expect(screen.getByRole("alertdialog")).toBe(dialog);
		expect(screen.getByText(t("settings.mail.storage"))).toBe(error);
		expect(invoke.mock.calls.filter(([name, args]) => name === "mail_projects" && !args?.servers)).toHaveLength(1);
		expect(action).toHaveBeenCalledTimes(1);
	});

	it("cancels stale confirmation before the next render and refreshes on native changes", async () => {
		show();
		await screen.findByText("Studio");
		expect(listen).toHaveBeenCalledWith("mail-connections-changed", expect.any(Function));
		fireEvent.keyDown(screen.getByRole("button", { name: t("settings.mail.add") }), { key: "Enter" });
		fireEvent.click(await screen.findByRole("menuitem", { name: "Garden" }));
		const dialog = await screen.findByRole("alertdialog");
		const confirm = within(dialog).getByRole("button", { name: t("settings.mail.add") });
		connections = [{ ...mail, needsSignIn: true }];
		projects.mockResolvedValue({ complete: true, projects: [{ project: studio, name: "Renamed" }] });
		act(() => {
			listen.mock.calls[0][1]();
			fireEvent.click(confirm);
		});
		await screen.findByText("Renamed");
		expect(screen.getByText(t("settings.mail.ended"))).toBeTruthy();
		expect(screen.queryByRole("alertdialog")).toBeNull();
		expect(action).not.toHaveBeenCalled();
		cleanup();
		await waitFor(() => expect(unlisten).toHaveBeenCalledTimes(1));
	});

	it("ignores an older response after a native change arrives during sign-in", async () => {
		connections = [{ ...mail, needsSignIn: true }];
		show();
		await screen.findByText("Studio");
		let finish!: (value: unknown) => void;
		action.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
		press("agents.signIn.again");
		connections = [];
		await act(async () => {
			listen.mock.calls[0][1]();
			finish({ connections: [mail] });
		});
		await screen.findByText(t("settings.mail.setup"));
		expect(screen.queryByText("Studio")).toBeNull();
	});
});

describe("Apps › Issue tracker", () => {
	const issuesHost = "mcp.example.com";
	const tracker = { ...mail, service: "issues", id: "c".repeat(32), name: "Orchard", address: "Orchard", projects: [garden] };

	it("keeps mail usable on desktops without issue tracker support", async () => {
		show();
		await screen.findByText(mail.address);
		expect(screen.queryByText(t("settings.issues.title"))).toBeNull();
	});

	it("signs in through the fixed native service and waits for a separate project confirmation", async () => {
		invoke.mockResolvedValueOnce({ issuesHost, connections: [mail] });
		show();
		await screen.findByText(t("settings.issues.browser", { host: issuesHost }));
		action.mockResolvedValueOnce(null);
		fireEvent.click(within(screen.getByRole("region", { name: t("settings.issues.title") })).getByRole("button", { name: t("settings.issues.connect") }));
		await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
		expect(screen.queryByText(tracker.name)).toBeNull();
		expect(action).toHaveBeenCalledWith("issues_connect", {});
		action.mockResolvedValueOnce({ issuesHost, connections: [mail, { ...tracker, projects: [] }] });
		fireEvent.click(within(screen.getByRole("region", { name: t("settings.issues.title") })).getByRole("button", { name: t("settings.issues.connect") }));
		const row = within(await screen.findByRole("region", { name: tracker.name }));
		expect(row.getByText(t("settings.apps.none"))).toBeTruthy();
		expect(row.getByText(issuesHost)).toBeTruthy();
		expect(within(screen.getByRole("region", { name: t("settings.issues.title") })).queryByText(t("settings.issues.connect"))).toBeNull();
		fireEvent.keyDown(row.getByRole("button", { name: t("settings.mail.add") }), { key: "Enter" });
		fireEvent.click(await screen.findByRole("menuitem", { name: "Garden" }));
		const confirm = await row.findByRole("alertdialog");
		expect(confirm.textContent).toContain(t("settings.issues.grant", { address: tracker.address, project: "Garden" }));
		expect(action).toHaveBeenCalledTimes(2);
		action.mockResolvedValueOnce({ issuesHost, connections: [mail, tracker] });
		fireEvent.click(within(confirm).getByRole("button", { name: t("settings.mail.add") }));
		await row.findByText("Garden");
		expect(action).toHaveBeenLastCalledWith("mail_project", { id: tracker.id, project: garden, allow: true });
		expect(screen.getByText("Studio")).toBeTruthy();
	});

	it("displays the new workspace without reusing grants when signing in again", async () => {
		invoke.mockResolvedValueOnce({ issuesHost, connections: [{ ...tracker, needsSignIn: true }] });
		show();
		await screen.findByText(t("settings.issues.endedProjects", { projects: "Garden" }));
		expect(screen.queryByText("Garden")).toBeNull();
		expect(screen.queryByRole("button", { name: t("settings.mail.remove", { project: "Garden" }) })).toBeNull();
		expect(screen.queryByText(t("settings.mail.add"))).toBeNull();
		expect(screen.queryByText(t("settings.mail.another"))).toBeNull();
		action.mockResolvedValueOnce({ issuesHost, connections: [{ ...tracker, name: "Lake", address: "Lake", projects: [] }] });
		press("agents.signIn.again");
		await screen.findByText("Lake");
		expect(action).toHaveBeenCalledWith("mail_reconnect", { id: tracker.id });
		expect(screen.queryByText("Garden")).toBeNull();
		expect(screen.getByText(t("settings.apps.none"))).toBeTruthy();
	});

	it("summarizes previous projects only in the expired warning", async () => {
		const projects = [garden, studio, { ...garden, id: "a" }, { ...garden, id: "b" }];
		invoke.mockResolvedValueOnce({ issuesHost, connections: [{ ...tracker, projects, needsSignIn: true }] });
		show();
		const names = listOf(["Garden", "Studio", t("settings.issues.more", { count: 2 })]);
		await screen.findByText(t("settings.issues.endedProjects", { projects: names }));
		expect(screen.queryByText("Garden")).toBeNull();
	});

	it("distinguishes a saved restriction from a renewal still waiting to be saved", async () => {
		const pending = { ...tracker, unsaved: true, renewalPending: true };
		invoke.mockResolvedValueOnce({ issuesHost, connections: [pending] });
		show();
		await screen.findByText(t("settings.apps.unsaved"));
		invoke.mockResolvedValueOnce({ issuesHost, connections: [{ ...pending, unsaved: false }] });
		await act(async () => listen.mock.calls[0][1]());
		await screen.findByText(t("settings.apps.accessSaved"));
		expect(screen.getByText(t("settings.issues.renewal"))).toBeTruthy();
		expect(screen.getByText(t("common.retry"))).toBeTruthy();
	});

	it("offers to save a renewed sign-in without blocking disconnect", async () => {
		invoke.mockResolvedValueOnce({ issuesHost, connections: [{ ...tracker, renewalPending: true }] });
		show();
		await screen.findByText(t("settings.issues.renewal"));
		expect(screen.getByText(t("settings.mail.disconnect"))).toBeTruthy();
		action.mockResolvedValueOnce({ issuesHost, connections: [tracker] });
		press("common.retry");
		await waitFor(() => expect(screen.queryByText(t("settings.issues.renewal"))).toBeNull());
		expect(action).toHaveBeenCalledWith("mail_retry", { id: tracker.id });
		press("settings.mail.disconnect");
		expect(screen.getByRole("alertdialog").textContent).toContain(t("settings.issues.disconnect", { name: tracker.name }));
		action.mockResolvedValueOnce({ issuesHost, connections: [], missingSignIn: true });
		press("settings.mail.disconnect");
		await screen.findByText(t("settings.issues.missingSignIn", { address: tracker.address }));
		expect(action).toHaveBeenLastCalledWith("mail_disconnect", { id: tracker.id });
	});

	it("refuses unknown service kinds instead of offering the mail flow", async () => {
		invoke.mockResolvedValueOnce({ issuesHost, connections: [{ ...tracker, service: "unknown" }] });
		show();
		await screen.findByText(t("settings.apps.unavailable"));
		expect(screen.queryByText(t("settings.mail.add"))).toBeNull();
		expect(screen.queryByText(t("settings.issues.connect"))).toBeNull();
	});
});

describe("Apps › Add by address", () => {
	const custom = { ...mail, service: "custom", id: "d".repeat(32), name: "Documents", address: "https://docs.example/mcp", projects: [] };
	const rule = { id: "e".repeat(32), project: garden, tool: "add_comment" };
	const granted = { ...custom, projects: [studio, garden], rules: [rule] };

	it.each([
		{ ...rule, id: "invalid" },
		{ ...rule, tool: "add comment" },
		{ ...rule, project: { ...garden, rootId: "replaced" } },
	])("rejects a malformed rule or a rule outside its grant (%#)", async invalid => {
		invoke.mockResolvedValueOnce({ connections: [{ ...granted, rules: [invalid] }] });
		show();
		await screen.findByText(t("settings.apps.unavailable"));
		expect(screen.queryByText(t("common.remove"))).toBeNull();
	});

	it("focuses Sign in again for the exact expired connection from About without signing in", async () => {
		const expired = { ...custom, needsSignIn: true };
		connections = [{ ...expired, id: "e".repeat(32) }, expired];
		render(<TooltipProvider><AppsPage targetConnection={expired.id} /></TooltipProvider>);
		const buttons = await screen.findAllByRole("button", { name: t("agents.signIn.again") });
		expect(buttons).toHaveLength(2);
		await waitFor(() => expect(document.activeElement).toBe(buttons[1]));
		expect(action).not.toHaveBeenCalled();
	});

	it("opens the exact rule from Work and removes only that rule without changing the project", async () => {
		const other = { ...rule, id: "f".repeat(32), project: studio };
		const both = { ...granted, rules: [other, rule] };
		connections = [both];
		render(<TooltipProvider><AppsPage targetRule={rule.id} /></TooltipProvider>);
		const row = await screen.findByRole("group", { name: "Garden · add_comment" });
		expect(document.activeElement).toBe(row);
		expect(screen.queryByText(t("settings.custom.ask"))).toBeNull();
		expect(action).not.toHaveBeenCalled();
		action.mockResolvedValueOnce({ connections: [{ ...granted, rules: [other] }] });
		fireEvent.click(within(row).getByRole("button", { name: t("common.remove") }));
		await waitFor(() => expect(row.isConnected).toBe(false));
		expect(action).toHaveBeenCalledWith("mail_remove_rule", { id: custom.id, ruleId: rule.id });
		expect(screen.getByRole("group", { name: "Studio · add_comment" })).toBeTruthy();
		expect(screen.getByText("Garden")).toBeTruthy();
	});

	it("keeps an old Work link separate from a new rule for the same tool", async () => {
		connections = [granted];
		render(<TooltipProvider><AppsPage targetRule={"f".repeat(32)} /></TooltipProvider>);
		const notice = await screen.findByText(t("settings.custom.ruleGone"));
		expect(document.activeElement).toBe(notice);
		expect(screen.getByText(rule.tool)).toBeTruthy();
		expect(action).not.toHaveBeenCalled();
	});

	it("allows another restriction while pending and reports recovery without pressing Save now", async () => {
		const pending = { ...granted, unsaved: true };
		connections = [pending];
		show();
		await screen.findByText(t("settings.apps.unsaved"));
		expect(screen.getByRole("button", { name: t("settings.apps.saveNow") })).toBeTruthy();
		action.mockResolvedValueOnce({ connections: [{ ...pending, rules: [] }] });
		press("common.remove");
		await waitFor(() => expect(screen.queryByText(rule.tool)).toBeNull());
		const latest = { ...pending, rules: [], projects: [studio] };
		action.mockResolvedValueOnce({ connections: [latest] });
		fireEvent.click(screen.getByRole("button", { name: t("settings.mail.remove", { project: "Garden" }) }));
		await waitFor(() => expect(screen.queryByText("Garden")).toBeNull());
		expect(screen.queryByText(t("settings.mail.add"))).toBeNull();
		connections = [{ ...latest, unsaved: false }];
		await act(async () => listen.mock.calls[0][1]());
		await screen.findByText(t("common.saved"));
		await act(async () => listen.mock.calls[0][1]({ payload: "usage" }));
		expect(screen.getByText(t("common.saved"))).toBeTruthy();
		await act(async () => listen.mock.calls[0][1]());
		await screen.findByText(t("common.saved"));
		expect(screen.queryByText(t("settings.apps.saveNow"))).toBeNull();
		expect(screen.queryByText(rule.tool)).toBeNull();
		expect(action.mock.calls).toEqual([
			["mail_remove_rule", { id: custom.id, ruleId: rule.id }],
			["mail_project", { id: custom.id, project: garden, allow: false }],
		]);
		action.mockRejectedValueOnce("storage");
		fireEvent.click(await screen.findByRole("button", { name: t("settings.mail.remove", { project: "Studio" }) }));
		await screen.findByText(t("settings.mail.storage"));
		expect(screen.queryByText(t("common.saved"))).toBeNull();
	});

	it("shows an unsaved removal and retries the save without repeating Remove", async () => {
		connections = [granted];
		show();
		await screen.findByText(rule.tool);
		action.mockResolvedValueOnce({ connections: [{ ...granted, rules: [], unsaved: true }] });
		press("common.remove");
		await screen.findByText(t("settings.apps.unsaved"));
		expect(screen.queryByText(rule.tool)).toBeNull();
		action.mockResolvedValueOnce({ connections: [{ ...granted, rules: [] }] });
		press("settings.apps.saveNow");
		await screen.findByText(t("settings.custom.ask"));
		expect(action.mock.calls).toEqual([
			["mail_remove_rule", { id: custom.id, ruleId: rule.id }],
			["mail_retry", { id: custom.id }],
		]);
	});

	it("shows the host before connecting and requires separate confirmation for project access", async () => {
		show();
		const section = within(await screen.findByRole("region", { name: t("settings.custom.title") }));
		const input = section.getByRole("textbox");
		const connect = section.getByRole("button", { name: t("settings.issues.connect") }) as HTMLButtonElement;
		expect(connect.disabled).toBe(true);
		fireEvent.change(input, { target: { value: "h" } });
		expect(connect.disabled).toBe(true);
		expect(section.queryByRole("alert")).toBeNull();
		fireEvent.blur(input);
		expect(section.getByRole("alert").textContent).toBe(t("settings.custom.invalid"));
		fireEvent.change(input, { target: { value: "https://localhost/mcp" } });
		expect(connect.disabled).toBe(true);
		expect(section.getByRole("alert").textContent).toBe(t("settings.custom.invalid"));
		fireEvent.change(input, { target: { value: " https://Docs.Example/mcp " } });
		expect(section.getByText(t("settings.issues.browser", { host: "docs.example" }))).toBeTruthy();
		expect(action).not.toHaveBeenCalled();
		action.mockResolvedValueOnce({ connections: [mail, custom] });
		fireEvent.click(connect);
		const row = within(await section.findByRole("region", { name: custom.name }));
		expect(row.getByText("docs.example")).toBeTruthy();
		expect(row.getByText(t("settings.custom.ask"))).toBeTruthy();
		expect(row.getByText(t("settings.apps.none"))).toBeTruthy();
		expect(action).toHaveBeenCalledWith("custom_connect", { address: custom.address });
		fireEvent.keyDown(row.getByRole("button", { name: t("settings.mail.add") }), { key: "Enter" });
		fireEvent.click(await screen.findByRole("menuitem", { name: "Garden" }));
		const confirm = await row.findByRole("alertdialog");
		expect(confirm.textContent).toContain(t("settings.custom.grant", { project: "Garden", address: "docs.example" }));
		expect(action).toHaveBeenCalledTimes(1);
		action.mockResolvedValueOnce({ connections: [mail, { ...custom, projects: [garden] }] });
		fireEvent.click(within(confirm).getByRole("button", { name: t("settings.mail.add") }));
		await row.findByText("Garden");
		expect(action).toHaveBeenLastCalledWith("mail_project", { id: custom.id, project: garden, allow: true });
	});

	it("does not repeat the host when a custom service reports no separate name", async () => {
		connections = [mail, { ...custom, name: "docs.example" }];
		show();
		const row = within(await screen.findByRole("region", { name: "docs.example" }));
		expect(row.getAllByText("docs.example")).toHaveLength(1);
		expect(row.getByText(t("settings.custom.ask"))).toBeTruthy();
	});

	it("asks before opening the browser when a custom service signs in on another host", async () => {
		show();
		const section = within(await screen.findByRole("region", { name: t("settings.custom.title") }));
		const input = section.getByRole("textbox");
		fireEvent.change(input, { target: { value: custom.address } });
		action.mockResolvedValueOnce({ connections: [mail], confirmSignInHost: "id.other.example" });
		fireEvent.click(section.getByRole("button", { name: t("settings.issues.connect") }));
		const confirm = await section.findByRole("alertdialog");
		expect(confirm.textContent).toContain(t("settings.custom.signInHost", { host: "docs.example", signInHost: "id.other.example" }));
		expect(action).toHaveBeenCalledWith("custom_connect", { address: custom.address });
		action.mockResolvedValueOnce({ connections: [mail, custom] });
		fireEvent.click(within(confirm).getByRole("button", { name: t("settings.custom.continue") }));
		await section.findByRole("region", { name: custom.name });
		expect(action).toHaveBeenLastCalledWith("custom_connect", { address: custom.address, signInHost: "id.other.example" });
	});

	it("reports when disconnect removed a custom connection without upstream confirmation", async () => {
		connections = [mail, custom];
		show();
		const row = within(await screen.findByRole("region", { name: custom.name }));
		fireEvent.click(row.getByRole("button", { name: t("settings.mail.disconnect") }));
		action.mockResolvedValueOnce({ connections: [mail], unconfirmedRevocation: true });
		fireEvent.click(within(row.getByRole("alertdialog")).getByRole("button", { name: t("settings.mail.disconnect") }));
		await screen.findByText(t("settings.custom.unconfirmedDisconnect", { host: "docs.example" }));
		expect(screen.queryByRole("region", { name: custom.name })).toBeNull();
	});

	it.each([["custom_no_self_registration", "settings.custom.registration"], ["custom_no_tools", "settings.custom.noTools"]])(
		"shows one refusal and no pending connection for %s", async (code, key) => {
			show();
			const section = within(await screen.findByRole("region", { name: t("settings.custom.title") }));
			fireEvent.change(section.getByRole("textbox"), { target: { value: custom.address } });
			action.mockRejectedValueOnce(code);
			fireEvent.click(section.getByRole("button", { name: t("settings.issues.connect") }));
			const notice = await section.findByRole("status");
			expect(notice.textContent).toBe(t(key));
			expect(notice.className).toContain("text-status-warn");
			expect(section.queryByRole("alert")).toBeNull();
			expect(section.queryByText(t("settings.mail.add"))).toBeNull();
		});
});

it("keeps expired custom services private through reconnect and disconnect", async () => {
	const custom = { ...mail, service: "custom", name: "Library", address: "https://library.example/mcp", needsSignIn: true };
	invoke.mockResolvedValueOnce({ connections: [custom] });
	show();
	await screen.findByText(t("settings.custom.ended"));
	expect(screen.queryByText("Studio")).toBeNull();
	expect(screen.queryByText(t("settings.mail.add"))).toBeNull();
	const renewed = { ...custom, id: "e".repeat(32), projects: [], needsSignIn: false };
	action.mockResolvedValueOnce({ connections: [renewed] });
	press("agents.signIn.again");
	await screen.findByText(t("settings.apps.none"));
	expect(action).toHaveBeenCalledWith("mail_reconnect", { id: custom.id });
	press("settings.mail.disconnect");
	expect(screen.getByRole("alertdialog").textContent).toContain("library.example");
	action.mockResolvedValueOnce({ connections: [], missingSignIn: true });
	press("settings.mail.disconnect");
	await screen.findByText(t("settings.custom.missingSignIn", { host: "library.example" }));
	expect(screen.queryByText(custom.name)).toBeNull();
	expect(action).toHaveBeenLastCalledWith("mail_disconnect", { id: renewed.id });
});

it("keeps the menu's distinguishing project label in the grant, with separate writing directions", async () => {
	const name = "حديقة";
	const entries = ["east", "west"].map((id, i) => ({
		name,
		project: { ...garden, id, remote: { name, server: "server-one", user: "sprout", key: String(i).repeat(64),
			target: { source: "ssh", hostId: "server-one", remote: { host: "Cedar", user: "sprout", port: 22 } } } },
	}));
	projects.mockResolvedValue({ ...local, projects: [...local.projects, ...entries] });
	show();
	await screen.findByText("Studio");
	fireEvent.keyDown(screen.getByRole("button", { name: t("settings.mail.add") }), { key: "Enter" });
	const project = "\u2068حديقة (west)\u2069";
	const server = "\u2068Cedar\u2069";
	fireEvent.click(await screen.findByRole("menuitem", { name: t("settings.apps.onServer", { name: project, server }) }));
	expect((await screen.findByRole("alertdialog")).textContent)
		.toContain(t("settings.mail.serverQuestion", { project, server, address: mail.address }));
});

it("asks to allow a project again only after a different key is proved", async () => {
	const remote = { name: "Garden", server: "server-one", user: "sprout", key: "e".repeat(64),
		target: { source: "ssh", hostId: "server-one", remote: { host: "Cedar", user: "sprout", port: 22 } } };
	const saved = { ...mail, serverProjects: [{ ...garden, remote }] };
	const label = t("settings.apps.onServer", { name: "\u2068Garden\u2069", server: "\u2068Cedar\u2069" });
	const message = t("settings.apps.serverKeyChanged");
	connections = [saved];
	show();
	await screen.findByText(label);
	expect(screen.queryByText(message)).toBeNull();

	const changed = { ...remote, key: "f".repeat(64) };
	const project = { ...garden, remote: changed };
	projects.mockResolvedValue({ ...local, projects: [...local.projects, { project, name: remote.name }] });
	const stuck = { ...mail, serverProjects: [{ ...garden, remote: { ...remote, keyChanged: true } }] };
	const row = screen.getByText(label);
	let finish!: (value: unknown) => void;
	let finishProjects!: (value: unknown) => void;
	invoke.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
	projects.mockReturnValueOnce(new Promise(resolve => { finishProjects = resolve; }));
	await act(async () => listen.mock.calls[0][1]({ payload: "server" }));
	expect(screen.getByText(label)).toBe(row);
	expect(screen.getByText("Studio")).toBeTruthy();
	expect(screen.queryByText(message)).toBeNull();
	connections = [stuck];
	await act(async () => listen.mock.calls[0][1]({ payload: "server" }));
	await screen.findByText(message);
	await act(async () => {
		finish({ connections: [saved] });
		finishProjects(local);
	});
	expect(screen.getByText(message)).toBeTruthy();
	expect(screen.getByText(label)).toBe(row);
	expect(invoke.mock.calls.filter(([name, args]) => name === "mail_projects" && args?.servers)).toHaveLength(3);
	expect(screen.getAllByText(label)).toHaveLength(1);
	fireEvent.keyDown(screen.getByRole("button", { name: t("settings.mail.add") }), { key: "Enter" });
	fireEvent.click(await screen.findByRole("menuitem", { name: label }));
	const dialog = await screen.findByRole("alertdialog");
	expect(action).not.toHaveBeenCalled();
	action.mockResolvedValueOnce({ connections: [{ ...mail, serverProjects: [project] }] });
	fireEvent.click(within(dialog).getByRole("button", { name: t("settings.mail.add") }));
	await screen.findByText(label);
	expect(action).toHaveBeenCalledWith("mail_project", { id: mail.id, project: garden, server: changed.key, allow: true });
	expect(screen.queryByText(message)).toBeNull();
	expect(screen.getAllByText(label)).toHaveLength(1);
});

it("names the login before the grant and lets the person revoke even when the server is away", async () => {
	const remote = { name: "Garden", server: "server-one", user: "sprout", key: "e".repeat(64),
		target: { source: "ssh", hostId: "server-one", remote: { host: "Cedar", user: "sprout", port: 22 } } };
	const entry = { project: { ...garden, remote }, name: "Garden" };
	projects.mockResolvedValue({ ...local, projects: [...local.projects, entry] });
	show();
	await screen.findByText("Studio");
	fireEvent.keyDown(screen.getByRole("button", { name: t("settings.mail.add") }), { key: "Enter" });
	const label = t("settings.apps.onServer", { name: "\u2068Garden\u2069", server: "\u2068Cedar\u2069" });
	fireEvent.click(await screen.findByRole("menuitem", { name: label }));
	const dialog = await screen.findByRole("alertdialog");
	const question = t("settings.mail.serverQuestion", { project: "\u2068Garden\u2069", server: "\u2068Cedar\u2069", address: mail.address });
	const paragraphs = [t("settings.apps.serverWarning"),
		t("settings.apps.serverGrant", { project: "\u2068Garden\u2069", server: "\u2068Cedar\u2069", user: "\u2068sprout\u2069" }), question];
	expect(dialog.getAttribute("aria-label")).toBe(paragraphs.join(" "));
	expect([...dialog.querySelectorAll("span > span")].map(node => node.textContent)).toEqual(paragraphs);
	expect(action).not.toHaveBeenCalled();
	projects.mockResolvedValue(local);
	const used = { agent: "Robin", at: 1234 };
	action.mockResolvedValueOnce({ connections: [{ ...mail, serverProjects: [{ ...garden, remote: { ...remote, used } }] }] });
	fireEvent.click(within(dialog).getByRole("button", { name: t("settings.mail.add") }));
	await screen.findByText(/Robin/);
	expect(action).toHaveBeenCalledWith("mail_project", { id: mail.id, project: garden, server: remote.key, allow: true });
	action.mockResolvedValueOnce({ connections: [mail] });
	fireEvent.click(screen.getByRole("button", { name: t("settings.mail.remove", { project: label }) }));
	await waitFor(() => expect(screen.queryByText(label)).toBeNull());
	expect(action).toHaveBeenLastCalledWith("mail_project", { id: mail.id, project: garden, server: remote.key, allow: false });
});
