// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { WorkSideApps } from "./WorkSideApps";

const { invoke, listen, inspect } = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn(), inspect: vi.fn() }));
vi.mock("@tauri-apps/api/core", async original => ({ ...await original<object>(), invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));
vi.mock("@/lib/agents/agentRuntimeProjectionInspection", () => ({ inspectAgentRuntimeProjection: inspect }));

const agent = managedAgentFixture({ projectId: "window-project" });
const studio = { id: "studio", scopeId: "personal", rootId: "desk", repositoryId: "art" };
const mail = { id: "a".repeat(32), name: "Office", address: "work@example.org", projects: [studio],
	needsSignIn: false, temporary: false, removing: false };
const expired = { ...mail, id: "b".repeat(32), name: "Personal", address: "home@example.org", needsSignIn: true };
const custom = { ...expired, service: "custom", address: "https://notes.example.org/mcp", name: "Library" };
const runtime = { state: "stable", interactionProfile: "native_cli", sessionId: agent.sessionId,
	workspaceId: "workspace-1", routeAuthority: testDureBackendRouteAuthority("backend", "1"),
	projectionContext: { workspace: { projectId: "studio" } } };
const reconnect = () => screen.getByRole("button", { name: t("work.new.reconnect") });
const action = vi.fn();
let connections: unknown[];
let project: typeof studio & { remote?: unknown };
beforeEach(() => {
	connections = [mail, expired];
	project = studio;
	listen.mockResolvedValue(() => {});
	inspect.mockResolvedValue(runtime);
	invoke.mockImplementation(async (command, args) => {
		if (command === "mail_connections") return { connections };
		if (command === "mail_projects") return { complete: true, projects: [{ project, name: "Studio" }] };
		return action(command, args);
	});
});
afterEach(() => { cleanup(); vi.resetAllMocks(); });

it("shows only this terminal's grants, naming each mailbox and reconnecting the expired one in place", async () => {
	render(<WorkSideApps agent={agent} />);
	await screen.findByText(mail.name);
	expect(screen.getByText(expired.name)).toBeTruthy();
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

it("matches the current catalog, ignores usage, and hides the section on revocation", async () => {
	connections = [mail, { ...expired, removing: true }, { ...expired, unsaved: true },
		...Object.keys(studio).map(field => ({ ...expired, projects: [{ ...studio, [field]: "old" }] }))];
	render(<WorkSideApps agent={agent} />);
	await screen.findByText(t("settings.mail.title"));
	expect(screen.queryByText(mail.name)).toBeNull();
	expect(screen.queryByRole("button")).toBeNull();
	const changed = listen.mock.calls[0][1];
	await act(async () => changed({ payload: "usage" }));
	expect(inspect).toHaveBeenCalledTimes(1);
	connections = [];
	await act(async () => changed({}));
	expect(screen.queryByRole("region")).toBeNull();
});

it("checks the server profile, login and grant key without falling back to a local project of the same ID", async () => {
	const authority = testDureBackendRouteAuthority("backend", "1", "server");
	const remote = { server: "server", name: "Studio", target: authority.target, user: "dure", key: "1".repeat(64) };
	project = { ...studio, remote };
	connections = [mail, { ...custom, projects: [], serverProjects: [project] },
		{ ...expired, projects: [], serverProjects: [{ ...studio, remote: { ...remote, key: "2".repeat(64) } }] }];
	inspect.mockResolvedValue({ ...runtime, routeAuthority: authority });
	const onServer = managedAgentFixture({ runtimeBinding: { ...managedBindingFixture(), source: "ssh", hostId: "host",
		backendProfileId: "server", createIdempotencyKey: "key", commandBridgeNonce: "nonce" } });
	render(<WorkSideApps agent={onServer} />);
	await screen.findByText(custom.name);
	expect(inspect).toHaveBeenCalledWith({ agentId: agent.id, backendProfileId: "server" });
	expect(invoke).toHaveBeenCalledWith("mail_projects", { servers: true });
	expect(screen.queryByText(t("settings.mail.title"))).toBeNull();
});

it("warns about choosing projects again and requires consent for a different sign-in host", async () => {
	connections = [custom];
	render(<WorkSideApps agent={agent} />);
	await screen.findByText(custom.name);
	fireEvent.click(reconnect());
	expect(screen.getByRole("alertdialog").textContent).toContain("notes.example.org");
	expect(action).not.toHaveBeenCalled();
	action.mockResolvedValueOnce({ connections, confirmSignInHost: "login.example.org" });
	fireEvent.click(screen.getByRole("button", { name: t("agents.signIn.again") }));
	await screen.findByText(t("settings.custom.signInHost", { host: "notes.example.org", signInHost: "login.example.org" }));
	expect(action).toHaveBeenCalledTimes(1);
	action.mockImplementation(() => {
		connections = [{ ...custom, id: "c".repeat(32), needsSignIn: false, projects: [] }];
		return { connections };
	});
	fireEvent.click(screen.getByRole("button", { name: t("settings.custom.continue") }));
	await waitFor(() => expect(screen.queryByRole("region")).toBeNull());
	expect(action).toHaveBeenLastCalledWith("mail_reconnect", { id: custom.id, signInHost: "login.example.org" });
});

it("drops an old read when a different terminal or Chat replaces the agent", async () => {
	let finish!: (value: typeof runtime) => void;
	inspect.mockReturnValueOnce(new Promise<typeof runtime>(resolve => { finish = resolve; }));
	const view = render(<WorkSideApps agent={agent} />);
	await waitFor(() => expect(inspect).toHaveBeenCalledTimes(1));
	view.rerender(<WorkSideApps agent={managedAgentFixture({ runtimeBinding: managedBindingFixture({ sessionId: "next" }) })} />);
	await waitFor(() => expect(inspect).toHaveBeenCalledTimes(2));
	await act(async () => finish(runtime));
	expect(screen.queryByRole("region")).toBeNull();
	view.rerender(<WorkSideApps agent={{ ...agent, interactionProfile: { schemaVersion: 1, kind: "structured_protocol",
		backendProfileId: "local", interactionSessionId: "chat" } }} />);
	expect(listen).toHaveBeenCalledTimes(2);
});
