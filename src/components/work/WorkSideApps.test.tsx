// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { onOpenSettings } from "@/lib/settings/settingsBus";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { WorkSideApps } from "./WorkSideApps";

const { invoke, listen } = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/core", async original => ({ ...await original<object>(), invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));

const agent = managedAgentFixture({ projectId: "window-project" });
const studio = { id: "studio", scopeId: "personal", rootId: "desk", repositoryId: "art" };
const mail = { id: "a".repeat(32), name: "Office", address: "work@example.org", projects: [studio],
	needsSignIn: false, temporary: false, removing: false };
const expired = { ...mail, id: "b".repeat(32), name: "Personal", address: "home@example.org", needsSignIn: true };
const custom = { ...expired, service: "custom", address: "https://notes.example.org/mcp", name: "Library" };
const grants = vi.fn();
const reconnect = () => screen.getByRole("button", { name: t("work.new.reconnect") });
const action = vi.fn();
let connections: unknown[];

beforeEach(() => {
	connections = [mail, expired];
	listen.mockResolvedValue(() => {});
	grants.mockResolvedValue([mail.id, expired.id]);
	invoke.mockImplementation(async (command, args) => {
		if (command === "mail_connections") return { connections, issuesHost: "issues.example.org" };
		if (command === "mail_agent_connections") return grants(args);
		return action(command, args);
	});
});
afterEach(() => { cleanup(); vi.resetAllMocks(); });

it("shows only this terminal's grants, naming each mailbox and reconnecting the expired one in place", async () => {
	render(<WorkSideApps agent={agent} />);
	await screen.findByText(mail.name);
	expect(screen.getByText(expired.name)).toBeTruthy();
	expect(screen.queryByText(expired.address)).toBeNull();
	expect(screen.getAllByRole("button")).toHaveLength(1);
	action.mockRejectedValueOnce("wrong_account");
	fireEvent.click(reconnect());
	expect((await screen.findByRole("alert")).textContent).toBe(t("settings.mail.wrong"));
	expect(action).toHaveBeenCalledWith("mail_reconnect", { id: expired.id });
	action.mockImplementation(() => {
		connections = [mail, { ...expired, needsSignIn: false }];
		return { connections };
	});
	fireEvent.click(reconnect());
	await waitFor(() => expect(screen.queryByRole("button")).toBeNull());
	expect(screen.getByText(expired.name)).toBeTruthy();
	expect(screen.queryByRole("alert")).toBeNull();
});

it("keeps the pending sign-in and its error through a connection refresh", async () => {
	let fail!: (reason: string) => void;
	action.mockReturnValueOnce(new Promise((_, reject) => { fail = reject; }));
	render(<WorkSideApps agent={agent} />);
	await screen.findByText(expired.name);
	fireEvent.click(reconnect());
	await act(async () => listen.mock.calls[0][1]({}));
	expect(reconnect().hasAttribute("disabled")).toBe(true);
	await act(async () => fail("storage"));
	expect(screen.getByRole("alert").textContent).toBe(t("settings.mail.storage"));
	expect(reconnect().hasAttribute("disabled")).toBe(false);
});

it("distinguishes expired mailboxes with the same name by their addresses", async () => {
	connections = [{ ...mail, needsSignIn: true }, { ...expired, name: mail.name }];
	render(<WorkSideApps agent={agent} />);
	const rows = await screen.findAllByRole("listitem");
	expect(rows[0].textContent).toContain(mail.address);
	expect(rows[1].textContent).toContain(expired.address);
	action.mockResolvedValueOnce(null);
	await act(async () => { fireEvent.click(screen.getAllByRole("button")[1]); });
	expect(action).toHaveBeenCalledWith("mail_reconnect", { id: expired.id });
});

it("distinguishes equally named address apps by host without showing their paths or queries", async () => {
	connections = [custom, { ...custom, id: mail.id, address: "https://docs.example.org/private?token=secret" }];
	render(<WorkSideApps agent={agent} />);
	await screen.findByText("docs.example.org");
	expect(screen.getByText("notes.example.org")).toBeTruthy();
	expect(screen.getByRole("region").textContent).not.toMatch(/private|secret/);
});

it("asks for a passive read and leaves Apps out when the store is locked", async () => {
	invoke.mockRejectedValueOnce("storage");
	render(<WorkSideApps agent={agent} />);
	await waitFor(() => expect(invoke).toHaveBeenCalledWith("mail_connections", { passive: true }));
	expect(grants).not.toHaveBeenCalled();
	expect(screen.queryByRole("region")).toBeNull();
});

it("shows only granted IDs, ignores usage, and hides the section on revocation", async () => {
	connections = [mail, expired];
	grants.mockResolvedValue([mail.id]);
	render(<WorkSideApps agent={agent} />);
	await screen.findByText(t("settings.mail.title"));
	expect(screen.queryByText(mail.name)).toBeNull();
	expect(screen.queryByRole("button")).toBeNull();
	const changed = listen.mock.calls[0][1];
	await act(async () => changed({ payload: "usage" }));
	await act(async () => changed({ payload: "server" }));
	expect(grants).toHaveBeenCalledTimes(1);
	connections = [];
	await act(async () => changed({}));
	expect(screen.queryByRole("region")).toBeNull();
});

it("uses the terminal profile even when another profile granted access without falling back to a local project of the same ID", async () => {
	const authority = testDureBackendRouteAuthority("backend", "1", "server");
	const remote = { server: "server", name: "Studio", target: authority.target, user: "dure", key: "1".repeat(64) };
	const project = { ...studio, remote };
	connections = [mail, { ...custom, projects: [], serverProjects: [project] },
		{ ...expired, id: "c".repeat(32), projects: [], serverProjects: [{ ...studio, remote: { ...remote, key: "2".repeat(64) } }] }];
	grants.mockRejectedValueOnce("unavailable").mockResolvedValue([custom.id]);
	const onServer = managedAgentFixture({ runtimeBinding: { ...managedBindingFixture(), source: "ssh", hostId: "host",
		backendProfileId: "alias", createIdempotencyKey: "key", commandBridgeNonce: "nonce" } });
	render(<WorkSideApps agent={onServer} />);
	await waitFor(() => expect(grants).toHaveBeenCalledTimes(1));
	expect(screen.queryByRole("region")).toBeNull();
	const changed = listen.mock.calls[0][1];
	await act(async () => changed({ payload: "server" }));
	await screen.findByText(custom.name);
	expect(grants).toHaveBeenCalledWith({ agentId: agent.id, profile: "alias", session: { sessionId: "session-1", workspaceId: "workspace-1" } });
	expect(screen.queryByText(t("settings.mail.title"))).toBeNull();
	grants.mockRejectedValueOnce("unavailable");
	await act(async () => changed({ payload: "server" }));
	expect(screen.queryByRole("region")).toBeNull();
});

it.each([
	custom,
	{ ...expired, service: "issues", name: "Studio", address: "studio.example.org" },
])("opens Settings at the expired $service connection without starting sign-in", async row => {
	connections = [row];
	const open = vi.fn();
	const stop = onOpenSettings(open);
	try {
		render(<WorkSideApps agent={agent} />);
		fireEvent.click(await screen.findByRole("button", { name: t("work.new.reconnect") }));
		expect(open).toHaveBeenCalledWith("apps", { appConnectionId: row.id });
		expect(action).not.toHaveBeenCalled();
	} finally {
		stop();
	}
});

it("drops an old read when a different terminal or Chat replaces the agent", async () => {
	let finish!: (value: string[]) => void;
	grants.mockRejectedValue("unavailable").mockReturnValueOnce(new Promise<string[]>(resolve => { finish = resolve; }));
	const view = render(<WorkSideApps agent={agent} />);
	await waitFor(() => expect(grants).toHaveBeenCalledTimes(1));
	view.rerender(<WorkSideApps agent={managedAgentFixture({ runtimeBinding: managedBindingFixture({ sessionId: "next" }) })} />);
	await waitFor(() => expect(grants).toHaveBeenCalledTimes(2));
	await act(async () => finish([mail.id]));
	expect(screen.queryByRole("region")).toBeNull();
	view.rerender(<WorkSideApps agent={{ ...agent, interactionProfile: { schemaVersion: 1, kind: "structured_protocol",
		backendProfileId: "local", interactionSessionId: "chat" } }} />);
	expect(listen).toHaveBeenCalledTimes(2);
});
