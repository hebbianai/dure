// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, onTestFinished, vi } from "vitest";
import { setLang, t } from "@/lib/i18n";
import {
	type BackendActionOutcome,
	checkDureBackendSetup,
	setupDureBackend,
} from "@/lib/ipc/dureBackendActions";
import { listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import { DureBackendRequestError, resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import { DureAgentRunError } from "@/lib/ipc/dureAgentRun";
import * as startClient from "@/lib/ipc/dureAgentStart";
import * as projectBackend from "@/lib/agents/projectBackend";
import { readProviderCatalog } from "@/lib/ipc/providerCatalog";
import {
	startBackendSetup,
	useBackendActionStore,
} from "@/lib/platform/backendActions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { askOnSshKeyCard } from "@/lib/ssh/sshHostTrust";
import { draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import {
	NEW_AGENT_DRAFT,
	type NewAgentChoices,
} from "@/lib/work/newAgentDraft";
import { NewAgentNotStarted, prepareNewAgentStart } from "@/lib/work/startNewAgent";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useStore } from "@/store";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import {
	testDureBackendProfile,
	testDureBackendRouteAuthority,
} from "@/test/dureBackendRouteFixtures";
import { codexModelCatalog } from "@/test/providerModelCatalogFixtures";
import type { SshHostConfig } from "@/types";
import { WorkNewComposer } from "./WorkNewComposer";

vi.mock("./useWorkConversations", () => ({
	useWorkConversations: () => ({ rows: [] }),
	useRowName: () => "",
}));
vi.mock("./useNewAgentName", () => ({ useNewAgentName: () => "Check logs" }));
vi.mock("./WorkNewRecovery", () => ({ WorkNewRecovery: () => null }));
vi.mock("@/lib/ipc/dureBackendActions", () => ({
	checkDureBackendSetup: vi.fn(),
	setupDureBackend: vi.fn(),
}));
vi.mock("@/lib/ssh/sshHostTrust", async (original) => ({
	...(await original<typeof import("@/lib/ssh/sshHostTrust")>()),
	askOnSshKeyCard: vi.fn(),
}));
vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureBackendProfiles")>()),
	listDureBackendProfilesIfAny: vi.fn(),
}));
vi.mock("@/lib/ipc/dureBackend", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureBackend")>()),
	resolveSelectedDureBackendRouteAuthority: vi.fn(),
}));
const logins = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureAccountRecovery", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureAccountRecovery")>()),
	createAccountRecoveryClient: (profile: string) => ({
		get: async (provider: string) => logins(profile, provider),
	}),
}));
vi.mock("@/lib/ipc/providerCatalog", () => ({ readProviderCatalog: vi.fn() }));

const build: SshHostConfig = {
	id: "ssh-build",
	name: "Build box",
	host: "backend.example.test",
	user: "dure",
	port: 22,
	auth: "auto",
};
const other = { ...build, id: "ssh-lab", name: "Lab", host: "lab.test" };
const profile = testDureBackendProfile("build-box-2", "ssh");
const project = {
	id: "project",
	name: "Cedar",
	path: "/repo",
	sshHostId: build.id,
	kind: "ssh" as const,
	isRepo: true,
};
const choices: NewAgentChoices = {
	projectId: project.id,
	hostId: build.id,
	provider: "codex",
	accountId: null,
	accountChoice: "app_selected",
	model: codexModelCatalog[0].value,
	effort: "high",
	permission: "inherit",
	name: "Check logs",
	reportsTo: "lead",
	checkouts: { project: { kind: "own" } },
};
const note = {
	body: "Check the logs",
	files: [
		{ fileName: "log.txt", dataB64: "YQ==", bytes: 1, mediaType: "text/plain" },
	],
};
const ready = {
	kind: "checked",
	neededBytes: 500,
	freeBytes: 1000,
	stopsAtLogout: false,
	refusal: null,
} as const;
const done = { kind: "done", version: "0.2.123" } as const;
const launch = vi.fn();
const line = () =>
	document.querySelector('[data-slot="work-new-missing-backend"]');
const box = () =>
	screen.getByRole<HTMLTextAreaElement>("textbox", {
		name: t("agents.chat.composerLabel"),
	});
const send = () =>
	screen.getByRole<HTMLButtonElement>("button", {
		name: t("agents.chat.send"),
	});
const button = (name: string) =>
	screen.getByRole<HTMLButtonElement>("button", { name });
const read = vi.mocked(listDureBackendProfilesIfAny);
const setup = vi.mocked(setupDureBackend);
const check = vi.mocked(checkDureBackendSetup);
const route = vi.mocked(resolveSelectedDureBackendRouteAuthority);

function deferred<T>() {
	let resolve!: (value: T) => void;
	const promise = new Promise<T>((finish) => {
		resolve = finish;
	});
	return { promise, resolve };
}

beforeEach(() => {
	setLang("en");
	localStorage.clear();
	vi.resetAllMocks();
	read.mockResolvedValue([]);
	route.mockResolvedValue(
		testDureBackendRouteAuthority("build", "generation", profile.id),
	);
	logins.mockResolvedValue({ profiles: [], policy: null, logins: null });
	vi.mocked(readProviderCatalog).mockResolvedValue({
		models: codexModelCatalog,
	});
	check.mockResolvedValue(ready);
	useStore.setState({
		sshHosts: [build, other],
		projects: [project],
		agents: [],
		accounts: [],
	});
	useBackendCompatibilityStore.setState({
		backends: [],
		localBackend: { kind: "checking", remote: null, profileId: "build-box" },
	});
	useBackendActionStore.setState({ runs: {}, stopsAtLogout: {} });
	useWorkNewStore.setState({
		open: true,
		choices,
		attempt: null,
		started: null,
	});
	useComposerDrafts.setState({ drafts: new Map() });
	useComposerDrafts.getState().change(NEW_AGENT_DRAFT, () => note);
});
afterEach(cleanup);

it.each([
	["Send", "list"], ["Send", "generation"], ["queue", "list"], ["queue", "generation"],
] as const)("refreshes a refused %s after a changed %s and waits for another press", async (action, changed) => {
	onTestFinished(() => { vi.restoreAllMocks(); });
	read.mockResolvedValue([{ ...profile, offersProviderChoice: true, offersWorkLevelChoice: true, offersQueuedWorkLevelChoice: true }]);
	const first = testDureBackendRouteAuthority("build", "generation", profile.id);
	const second = changed === "generation" ? testDureBackendRouteAuthority("build", "next", profile.id) : first;
	const resolve = vi.spyOn(projectBackend, "resolveProjectBackend").mockResolvedValue(first);
	const pick = (model: string, levelRevision: number) => ({
		provider: "codex", profile: { kind: "provider_default" }, model, levelRevision, effort: "high",
		notice: { reason: "room", window: "weekly", leftPercent: 55 },
	});
	const updated = deferred<ReturnType<typeof pick>>();
	const suggest = vi.fn().mockResolvedValueOnce(pick("River", 4)).mockReturnValue(updated.promise);
	vi.spyOn(startClient, "createAgentStartClient").mockReturnValue({ ...startClient.createAgentStartClient(), suggestWorkLevel: suggest });
	const workLevel = { kind: "hard" } as const;
	useWorkNewStore.setState({ choices: { ...choices, reportsTo: null, autoProvider: true, workLevel, model: null } });
	const queue = vi.fn();
	const sendNow = action === "Send";
	const requested = sendNow ? launch : queue;
	requested.mockImplementationOnce(async (request) => {
		resolve.mockResolvedValue(second);
		try {
			if (changed === "generation") await prepareNewAgentStart(request);
			else if (sendNow) throw new DureAgentRunError("agent_spawn_revision_conflict", "Conflict");
			else throw new DureBackendRequestError("agent_spawn_revision_conflict", "Conflict",
				{ kind: "operation", disposition: "terminal" });
		} catch (error) {
			throw sendNow ? new NewAgentNotStarted(error) : error;
		}
		throw new Error("Expected the old backend generation to be rejected");
	}).mockRejectedValueOnce(new Error("Another refusal"));
	render(<WorkNewComposer launch={launch} queue={queue} queueSupported />);
	await act(async () => {});
	const press = () => sendNow ? send() : button(t("work.new.startWhenRoom"));
	expect(button(t("work.new.runSettings")).textContent).toContain("River");
	await act(async () => void fireEvent.click(press()));
	expect(requested.mock.calls[0]?.[0]).toMatchObject({
		workLevel: { ...workLevel, levelRevision: 4 }, workLevelRoute: first, effort: "high",
	});
	expect(suggest).toHaveBeenCalledTimes(2);
	expect(suggest.mock.lastCall?.[1]).toEqual(second);
	expect(box().value).toBe(note.body);
	if (changed === "list") expect(document.body.textContent).toContain("The list for Hard changed. Check the new choice and try again.");
	await act(async () => void fireEvent.click(press()));
	expect(requested).toHaveBeenCalledOnce();
	await act(async () => updated.resolve(pick("Stone", 5)));
	expect(button(t("work.new.runSettings")).textContent).toContain("Stone");
	expect(requested).toHaveBeenCalledOnce();
	await act(async () => void fireEvent.click(press()));
	expect(requested).toHaveBeenCalledTimes(2);
	expect(requested.mock.calls[1][0]).toMatchObject({
		workLevel: { ...workLevel, levelRevision: 5 }, workLevelRoute: second, effort: "high", body: note.body,
	});
	expect(sendNow ? queue : launch).not.toHaveBeenCalled();
});

it("keeps the chosen permission in New after queuing a kind and clears the one-start pins", async () => {
	onTestFinished(() => { vi.restoreAllMocks(); });
	read.mockResolvedValue([{ ...profile, offersProviderChoice: true, offersWorkLevelChoice: true, offersQueuedWorkLevelChoice: true }]);
	vi.spyOn(projectBackend, "resolveProjectBackend").mockResolvedValue(testDureBackendRouteAuthority("build", "generation", profile.id));
	vi.spyOn(startClient, "createAgentStartClient").mockReturnValue({
		...startClient.createAgentStartClient(),
		suggestWorkLevel: vi.fn().mockResolvedValue({ provider: "codex", model: "River", effort: "high", levelRevision: 4,
			profile: { kind: "provider_default" }, notice: { reason: "only_login" } }),
		suggestProvider: vi.fn().mockResolvedValue({ provider: "codex", profile: { kind: "provider_default" }, notice: { reason: "only_login" } }),
	});
	useWorkNewStore.setState({ choices: { ...choices, permission: "auto_edit", reportsTo: null, autoProvider: true, model: null,
		workLevel: { kind: "hard", providerId: "codex", executionProfile: { kind: "provider_default" } },
	} });
	const queue = vi.fn().mockResolvedValue({ profileId: profile.id, outcome: { kind: "already_started" } });
	render(<WorkNewComposer launch={launch} queue={queue} queueSupported />);
	await act(async () => {});
	await act(async () => void fireEvent.click(button(t("work.new.startWhenRoom"))));
	expect(queue).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ permission: "auto_edit", effort: "high" }));
	expect(useWorkNewStore.getState().choices).toMatchObject({
		permission: "auto_edit", autoProvider: true, workLevel: undefined, workLevelRoute: undefined, effort: null,
	});
});

async function show() {
	const view = render(<WorkNewComposer launch={launch} />);
	await act(async () => {});
	return view;
}

function kept() {
	expect(screen.queryByRole("dialog")).toBeNull();
	expect(box().value).toBe(note.body);
	expect(draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT)).toMatchObject({
		...note,
		sending: false,
	});
	expect(useWorkNewStore.getState()).toMatchObject({
		open: true,
		attempt: null,
	});
	expect(useWorkNewStore.getState().choices).toEqual(choices);
	expect(screen.getByRole("button", { name: new RegExp(`^${project.name}(?: · |$)`) })).toBeTruthy();
	expect(launch).not.toHaveBeenCalled();
}

async function openSetup(profileId = profile.id) {
	await show();
	expect(line()?.textContent).toContain(
		"Build box needs a Dure backend before agents can run there.",
	);
	await act(async () => void fireEvent.click(button("Set up…")));
	expect(check).toHaveBeenCalledExactlyOnceWith(build.id, profileId);
	expect(screen.queryByText("Start in a terminal")).toBeNull();
	expect(setup).not.toHaveBeenCalled();
	return screen.getByRole("dialog");
}

function blocked() {
	expect(send().getAttribute("aria-disabled")).toBe("true");
	fireEvent.click(send());
	fireEvent.keyDown(box(), { key: "Enter" });
	fireEvent.submit(box().closest("form")!);
	expect(launch).not.toHaveBeenCalled();
	expect(document.body.textContent).not.toContain(
		t("work.new.backendRequired"),
	);
}

it("blocks sends before and during setup, then reads this server's logins and models and focuses the draft", async () => {
	const install = deferred<BackendActionOutcome>();
	setup.mockReturnValue(install.promise);
	await show();
	blocked();
	await act(async () => void fireEvent.click(button("Set up…")));
	expect(setup).not.toHaveBeenCalled();
	fireEvent.click(button("Set up"));
	expect(setup).toHaveBeenCalledExactlyOnceWith(
		build.id,
		profile.id,
		expect.any(Function),
	);
	expect(line()?.textContent).toBe(t("settings.backends.setup.starting"));
	expect(line()?.querySelector(".dure-loader")).toBeTruthy();
	expect(line()?.querySelector("button")).toBeNull();
	act(() => setup.mock.calls[0][2]({ stage: "download", name: "Dure.deb" }));
	expect(line()?.textContent).toBe("Downloading and verifying Dure.deb…");
	blocked();
	button(t("work.new.runSettings")).focus();
	expect(logins).not.toHaveBeenCalled();
	read.mockResolvedValue([profile]);
	await act(async () => install.resolve(done));
	expect(route).toHaveBeenCalledWith(profile.id);
	expect(logins).toHaveBeenCalledWith(profile.id, choices.provider);
	expect(readProviderCatalog).toHaveBeenCalledWith({
		profileId: profile.id,
		providerId: choices.provider,
	});
	expect(button(t("work.new.runSettings")).textContent).toContain(
		codexModelCatalog[0].displayName,
	);
	expect(line()).toBeNull();
	expect(send().hasAttribute("aria-disabled")).toBe(false);
	expect(send().disabled).toBe(false);
	expect(document.activeElement).toBe(box());
	kept();
});

it("keeps the check's refusal and offers another check", async () => {
	check.mockResolvedValue({
		...ready,
		refusal: { code: "backend_install_disk_insufficient", message: "full" },
	});
	const dialog = await openSetup();
	expect(
		within(dialog)
			.getByRole("button", { name: "Set up" })
			.hasAttribute("disabled"),
	).toBe(true);
	fireEvent.click(button("Cancel"));
	expect(line()?.textContent).toContain(
		t("settings.backends.setup.failed.room"),
	);
	expect(button("Set up…")).toBeTruthy();
	expect(screen.queryByText("Start in a terminal")).toBeNull();
	blocked();
	kept();
});

it("keeps the failure from an install after leaving New and coming back", async () => {
	const install = deferred<BackendActionOutcome>();
	setup.mockReturnValue(install.promise);
	await openSetup();
	fireEvent.click(button("Set up"));
	cleanup();
	await act(async () =>
		install.resolve({
			kind: "refused",
			code: "backend_install_ssh_failed",
			message: "lost",
		}),
	);
	await show();
	expect(line()?.textContent).toContain(
		t("settings.backends.setup.failed.connection"),
	);
	expect(button("Set up…")).toBeTruthy();
	expect(screen.queryByText("Start in a terminal")).toBeNull();
	blocked();
	kept();
});

it("shows why the server refused the install, not only that it did", async () => {
	setup.mockResolvedValue({
		kind: "refused",
		code: "backend_install_ssh_failed",
		message: "the CLI's own words",
		login: { reason: "noAgent" },
	});
	await openSetup();
	await act(async () => fireEvent.click(button("Set up")));
	expect(line()?.textContent).toContain(t("settings.backends.setup.failed.login"));
	expect(line()?.textContent).toContain(t("settings.backends.refused.login.noAgent"));
	blocked();
	kept();
});

it("keeps the setup open while its Host is edited", async () => {
	check.mockResolvedValue({
		kind: "refused",
		code: "backend_install_ssh_failed",
		message: "",
		login: { reason: "keyRejected" },
	});
	await show();
	fireEvent.click(button("Set up…"));
	fireEvent.click(await screen.findByRole("button", { name: "Edit host" }));
	await act(async () => useStore.setState({ sshHosts: [{ ...build, auth: "key", keyPath: "~/.ssh/lab" }] }));
	expect(screen.getByRole("dialog", { name: "Edit SSH Host" })).toBeTruthy();
	check.mockClear();
	await act(async () => fireEvent.click(button("Cancel")));
	expect(check).toHaveBeenCalledTimes(1);
	expect(await screen.findByText("Set up a Dure backend on Build box?")).toBeTruthy();
});

it("returns from Cancel without installing", async () => {
	await openSetup();
	fireEvent.click(button("Cancel"));
	expect(setup).not.toHaveBeenCalled();
	expect(button("Set up…")).toBeTruthy();
	expect(screen.queryByText("Start in a terminal")).toBeNull();
	kept();
});

it("makes way for the host key card without closing New", async () => {
	check.mockResolvedValue({
		kind: "refused",
		code: "backend_profiles_add_host_key_unknown",
		message: "unknown",
	});
	vi.mocked(askOnSshKeyCard).mockResolvedValue({
		state: "waiting",
		fingerprint: "SHA256:build",
	});
	await openSetup();
	await act(async () => void fireEvent.click(button("Connect")));
	expect(askOnSshKeyCard).toHaveBeenCalledWith(build);
	expect(setup).not.toHaveBeenCalled();
	kept();
});

it("follows a setup started elsewhere only on its server, and reads it again on return", async () => {
	const install = deferred<BackendActionOutcome>();
	setup.mockReturnValue(install.promise);
	const running = startBackendSetup(build.id, profile.id);
	await show();
	act(() => setup.mock.calls[0][2]({ stage: "install" }));
	expect(line()?.textContent).toBe(t("settings.backends.setup.stage.install"));
	await act(async () =>
		useWorkNewStore.getState().change({ hostId: other.id }),
	);
	const lab = line()?.textContent;
	expect(lab).toContain("Lab needs a Dure backend");
	button(t("work.new.runSettings")).focus();
	read.mockResolvedValue([profile]);
	await act(async () => {
		install.resolve(done);
		await running;
	});
	expect(line()?.textContent).toBe(lab);
	expect(route).not.toHaveBeenCalled();
	expect(document.activeElement).toBe(button(t("work.new.runSettings")));
	await act(async () =>
		useWorkNewStore.getState().change({ hostId: build.id }),
	);
	expect(line()).toBeNull();
	expect(logins).toHaveBeenCalledWith(profile.id, choices.provider);
	expect(launch).not.toHaveBeenCalled();
});

it("leaves the keyboard with a person who types elsewhere, or only comes back to New", async () => {
	const install = deferred<BackendActionOutcome>();
	setup.mockReturnValue(install.promise);
	const elsewhere = document.body.appendChild(document.createElement("textarea"));
	try {
		await openSetup();
		fireEvent.click(button("Set up"));
		elsewhere.focus();
		read.mockResolvedValue([profile]);
		await act(async () => install.resolve(done));
		expect(line()).toBeNull();
		expect(document.activeElement).toBe(elsewhere);
		cleanup();
		render(<WorkNewComposer launch={launch} autoFocus={false} />);
		await act(async () => {});
		expect(line()).toBeNull();
		expect(document.activeElement).toBe(elsewhere);
	} finally {
		elsewhere.remove();
	}
});

it("ignores a late lookup after another server was chosen", async () => {
	const delayed = deferred<(typeof profile)[]>();
	read.mockReturnValueOnce(delayed.promise);
	await show();
	expect(line()).toBeNull();
	await act(async () =>
		useWorkNewStore.getState().change({ hostId: other.id }),
	);
	expect(line()?.textContent).toContain("Lab needs a Dure backend");
	await act(async () => delayed.resolve([profile]));
	expect(line()?.textContent).toContain("Lab needs a Dure backend");
	expect(logins).not.toHaveBeenCalled();
});

it("does not race a pending lookup with a send that could ask for an update", async () => {
	const delayed = deferred<(typeof profile)[]>();
	read.mockReturnValueOnce(delayed.promise);
	await show();
	expect(line()).toBeNull();
	blocked();
	await act(async () => delayed.resolve([]));
	expect(line()?.textContent).toContain("Build box needs a Dure backend");
	kept();
});

it.each(["password", "alias on Windows"] as const)(
	"offers only a terminal start for %s and still blocks Send",
	async (why) => {
		if (why === "alias on Windows") {
			setDesktopPlatform("windows");
			useStore.setState({
				sshHosts: [{ ...build, sshConfigAlias: "build", followsSshConfig: true }],
			});
		} else useStore.setState({ sshHosts: [{ ...build, auth: "password" }] });
		await show();
		const message = t(
			why === "alias on Windows"
				? "work.new.backendSshConfig"
				: "work.new.backendPassword",
			{ host: build.name },
		);
		expect(line()?.textContent).toBe(`${message}Start in a terminal`);
		expect(within(line() as HTMLElement).getAllByRole("button")).toEqual([
			button("Start in a terminal"),
		]);
		blocked();
		kept();
	},
);

it.each(["unreadable", "offline"] as const)(
	"keeps the offline message and Reconnect when %s",
	async (why) => {
		if (why === "unreadable") read.mockRejectedValue(new Error("unreadable"));
		else {
			read.mockResolvedValue([profile]);
			route.mockRejectedValue(new Error("offline"));
			useBackendCompatibilityStore.setState({
				backends: [
					{ kind: "unreachable", remote: null, profileId: profile.id },
				],
			});
		}
		await show();
		expect(line()).toBeNull();
		expect(screen.getByText("Build box is offline · Reconnect").getAttribute("role")).toBe("status");
		fireEvent.keyDown(button(t("work.new.runSettings")), { key: "Enter" });
		expect(screen.getByRole("menuitem", { name: t("work.new.reconnect") })).toBeTruthy();
		fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
		blocked();
	},
);

it("offers the gone backend's existing profile even if its route no longer answers", async () => {
	const pinned = testDureBackendProfile("pinned", "ssh");
	read.mockResolvedValue([pinned]);
	route.mockRejectedValue(new Error("gone"));
	useBackendCompatibilityStore.setState({
		backends: [{ kind: "gone", remote: null, profileId: pinned.id }],
	});
	await openSetup(pinned.id);
	expect(document.body.textContent).not.toContain("Build box is offline");
});

it("waits for a new route after setup even if the old profile was still readable", async () => {
	read.mockResolvedValue([profile]);
	useBackendCompatibilityStore.setState({
		backends: [{ kind: "gone", remote: null, profileId: profile.id }],
	});
	setup.mockResolvedValue(done);
	await openSetup();
	const fresh = deferred<(typeof profile)[]>();
	read.mockReturnValueOnce(fresh.promise);
	await act(async () => void fireEvent.click(button("Set up")));
	blocked();
	expect(logins).not.toHaveBeenCalled();
	await act(async () => fresh.resolve([profile]));
	expect(line()).toBeNull();
	expect(logins).toHaveBeenCalledWith(profile.id, choices.provider);
	kept();
});

it("still asks for an update if an existing backend cannot start an agent from a note", async () => {
	read.mockResolvedValue([profile]);
	launch.mockRejectedValueOnce(
		new NewAgentNotStarted(new Error(t("work.new.backendRequired"))),
	);
	await show();
	expect(line()).toBeNull();
	await act(async () => void fireEvent.keyDown(box(), { key: "Enter" }));
	expect(launch).toHaveBeenCalledOnce();
	const message = [t("work.new.backendRequired"), t("work.new.reviewOptions")].join(" · ");
	expect(screen.getByText(message).getAttribute("role")).toBe("status");
});

it.each(["shared", "moved", "ambiguous"])(
	"offers setup for a %s host instead of Reconnect",
	async (reason) => {
		const { host, user, port } = build;
		if (reason === "shared")
			useStore.setState({ sshHosts: [build, { ...other, host }] });
		read.mockResolvedValue(
			reason === "ambiguous"
				? [
						testDureBackendProfile("first", "ssh"),
						testDureBackendProfile("second", "ssh"),
					]
				: [
						testDureBackendProfile("pinned", "ssh", {
							target: {
								source: "ssh",
								hostId: "pinned",
								appHostId: reason === "shared" ? other.id : build.id,
								remote: {
									host: reason === "shared" ? host : "old.test",
									user,
									port,
								},
							},
						}),
					],
		);
		await openSetup();
		expect(document.body.textContent).not.toContain("Build box is offline");
	},
);
