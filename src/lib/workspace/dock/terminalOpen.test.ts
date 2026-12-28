// @vitest-environment jsdom
import { createDockview } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	remote: vi.fn(),
	managed: vi.fn(),
	standalone: vi.fn(),
}));

vi.mock("@/lib/hmux/remote/remoteHmuxTerminalSession", () => ({
	openRemoteHmuxTerminalDetached: mocks.remote,
}));
vi.mock("@/lib/sessions/managed/managedShellTerminal", () => ({
	createHmuxManagedShellTerminalOn: mocks.managed,
}));
vi.mock("@/lib/workspace/dock/standaloneShellTerminal", () => ({
	createHmuxStandaloneTerminalOn: mocks.standalone,
}));

import * as rollout from "@/lib/hmux/standalone/hmuxStandaloneRollout";
import { t } from "@/lib/i18n";
import { dismissToast, showErrorToast, subscribeToast, type ToastItem } from "@/lib/toast";
import {
	registerDockview,
	unregisterDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { createLocalTerminal } from "@/lib/workspace/dock/localTerminal";
import {
	markDesktopStartsEmpty,
	openDesktopInitialTerminal,
	openTerminal,
	openTerminalOnDesktop,
	openTerminalPanel,
} from "@/lib/workspace/dock/terminalOpen";
import type { FocusContext } from "@/lib/workspace/focusContext";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { currentPaneContentFocus } from "@/lib/workspace/pane/paneContentFocusHandoff";
import { useStore } from "@/store";

const host = {
	id: "host-1",
	name: "remote",
	host: "example.test",
	port: 22,
	user: "tester",
	auth: "auto" as const,
};

const cleanups: (() => void)[] = [];
let sequence = 0;

function mounted(desktopId = `terminal-open-${++sequence}`) {
	const element = document.createElement("div");
	document.body.append(element);
	const api = createDockview(element, {
		createComponent: () => ({
			element: document.createElement("div"),
			init() {},
		}),
	});
	api.layout(1000, 700);
	registerDockview(desktopId, api);
	cleanups.push(() => {
		unregisterDockview(desktopId, api);
		api.dispose();
		element.remove();
	});
	return { api, desktopId };
}

function focus(context: Partial<FocusContext> | null) {
	useStore.setState({
		focusCtx: context && {
			label: "focus",
			cwd: "/",
			source: "local",
			...context,
		},
	});
}

function backend({ managed = false, standalone = true } = {}) {
	vi.spyOn(rollout, "hmuxManagedShellReady").mockResolvedValue(managed);
	vi.spyOn(rollout, "hmuxStandaloneReady").mockResolvedValue(standalone);
}

beforeEach(() => {
	rollout.resetStandaloneCreateTracking();
	mocks.remote.mockReset().mockResolvedValue(undefined);
	mocks.managed.mockReset();
	mocks.standalone.mockReset().mockResolvedValue({
		sessionId: "standalone-created",
		workspaceId: "workspace-created",
		panelId: "pane-created",
	});
	useStore.setState({ sshHosts: [host], focusCtx: null });
	backend();
});

afterEach(() => {
	for (const cleanup of cleanups.splice(0)) cleanup();
	vi.restoreAllMocks();
	rollout.resetStandaloneCreateTracking();
});

describe("openTerminal", () => {
	it.each(["local", "ssh"] as const)("retains focus for a late %s terminal input opened from Spaces", async (kind) => {
		const { api, desktopId } = mounted();
		const { spaces, activeSpaceId } = useStore.getState();
		useStore.setState({ spaces: [{ id: desktopId, name: "Here" }], activeSpaceId: desktopId });
		cleanups.push(() => useStore.setState({ spaces, activeSpaceId }));
		const create = async () => {
			const pane = api.addPanel({ id: "new", component: "terminal" });
			return { panelId: pane.id, sessionId: "s", workspaceId: "w" };
		};
		mocks.standalone.mockImplementation(create);
		mocks.remote.mockImplementation(create);
		openTerminalOnDesktop(desktopId, kind === "ssh" ? { kind, hostId: host.id } : { kind: "inherited" });
		await vi.waitFor(() => expect(api.getPanel("new")).toBeDefined());
		expect(currentPaneContentFocus(api.getPanel("new")!.api)).toBeDefined();
	});

	it("leaves a newer focus choice alone when a host answers late", async () => {
		const { api, desktopId } = mounted();
		const { spaces, activeSpaceId } = useStore.getState();
		useStore.setState({ spaces: [{ id: desktopId, name: "Here" }], activeSpaceId: desktopId });
		cleanups.push(() => useStore.setState({ spaces, activeSpaceId }));
		const other = document.createElement("input");
		document.body.append(other);
		cleanups.push(() => other.remove());
		let reply!: (receipt: { panelId: string }) => void;
		const answer = new Promise<{ panelId: string }>((resolve) => { reply = resolve; });
		mocks.remote.mockReturnValue(answer);
		openTerminalOnDesktop(desktopId, { kind: "ssh", hostId: host.id });
		await vi.waitFor(() => expect(mocks.remote).toHaveBeenCalledOnce());
		other.focus();
		const pane = api.addPanel({ id: "late", component: "terminal" });
		reply({ panelId: pane.id });
		await answer;
		expect(currentPaneContentFocus(pane.api)).toBeUndefined();
		expect(document.activeElement).toBe(other);
	});

	it("replaces a repeated failed start and lets it fade without dismissing other errors", async () => {
		const { api } = mounted();
		vi.useFakeTimers();
		vi.spyOn(console, "error").mockImplementation(() => {});
		let items: readonly ToastItem[] = [];
		const stop = subscribeToast((next) => { items = next; });
		try {
			const other = showErrorToast("Keep this");
			mocks.standalone.mockRejectedValue(new Error("Could not start"));
			await openTerminal(api, { kind: "local" });
			await openTerminal(api, { kind: "local" });
			expect(items.map((item) => item.text)).toEqual(["Keep this", t("terminal.failure.create", { detail: "Could not start" })]);
			vi.advanceTimersByTime(15_000);
			expect(items.map((item) => item.id)).toEqual([other]);
		} finally {
			stop();
			for (const item of items) dismissToast(item.id);
			vi.useRealTimers();
		}
	});

	it("opens an SSH spec as that host's remote Hmux shell on the owning Space", async () => {
		const { api, desktopId } = mounted();
		let finish!: () => void;
		mocks.remote.mockReturnValueOnce(
			new Promise<void>((resolve) => {
				finish = resolve;
			}),
		);
		const settled = vi.fn();
		const opening = openTerminal(
			api,
			{
				kind: "ssh",
				hostId: "host-1",
				hostName: "remote",
				cwd: "/srv/repo",
				commandLine: "codex login",
				title: "Login",
			},
			{ direction: "right" },
		);
		void opening.then(settled);

		expect(mocks.remote).toHaveBeenCalledExactlyOnceWith({
			api,
			desktopId,
			hostId: "host-1",
			hostName: "remote",
			cwd: "/srv/repo",
			position: { direction: "right" },
			commandLine: "codex login",
			title: "Login",
		});
		await Promise.resolve();
		expect(settled).not.toHaveBeenCalled();
		finish();
		await opening;
		expect(settled).toHaveBeenCalledOnce();
		expect(mocks.managed).not.toHaveBeenCalled();
		expect(mocks.standalone).not.toHaveBeenCalled();
	});

	it("keeps a split from a removed SSH host remote, so it fails visibly instead of running locally", async () => {
		const { api } = mounted();
		await openTerminal(api, { kind: "ssh", hostId: "host-gone", cwd: "/x" });

		expect(mocks.remote).toHaveBeenCalledWith(
			expect.objectContaining({ hostId: "host-gone", cwd: "/x" }),
		);
		expect(mocks.standalone).not.toHaveBeenCalled();
	});

	it("does not open an SSH pane on a Dockview no Space owns", async () => {
		const element = document.createElement("div");
		const api = createDockview(element, {
			createComponent: () => ({
				element: document.createElement("div"),
				init() {},
			}),
		});
		const error = vi.spyOn(console, "error").mockImplementation(() => {});
		await openTerminal(api, { kind: "ssh", hostId: "host-1" });
		api.dispose();

		expect(mocks.remote).not.toHaveBeenCalled();
		expect(error).toHaveBeenCalledOnce();
	});

	it("inherits the focused SSH host's shell and folder", async () => {
		const { api, desktopId } = mounted();
		focus({ source: "ssh", hostId: "host-1", cwd: "/srv/repo" });
		await openTerminal(api, { kind: "inherited" }, { direction: "below" });

		expect(mocks.remote).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({
				desktopId,
				hostId: "host-1",
				hostName: "remote",
				cwd: "/srv/repo",
				position: { direction: "below" },
			}),
		);
		expect(mocks.standalone).not.toHaveBeenCalled();
	});

	it.each([
		{ focused: { source: "local", cwd: "/repo" } as const, cwd: "/repo" },
		{
			focused: {
				source: "ssh",
				hostId: "host-gone",
				cwd: "/srv/repo",
			} as const,
			cwd: undefined,
		},
		{ focused: null, cwd: undefined },
	])(
		"inherits a local shell from $focused.source focus in $cwd",
		async ({ focused, cwd }) => {
			const { api, desktopId } = mounted();
			focus(focused);
			await openTerminal(api, { kind: "inherited" });

			expect(mocks.remote).not.toHaveBeenCalled();
			expect(mocks.standalone).toHaveBeenCalledExactlyOnceWith(
				api,
				cwd,
				undefined,
				undefined,
				desktopId,
				{ operationId: expect.stringMatching(/^term-/) },
			);
		},
	);
});

describe("openTerminalPanel", () => {
	it("leaves a Space that is not mounted alone", async () => {
		await openTerminalPanel("unmounted", { kind: "ssh", hostId: "host-1" });
		await openTerminalPanel("unmounted", { kind: "local" });

		expect(mocks.remote).not.toHaveBeenCalled();
		expect(mocks.standalone).not.toHaveBeenCalled();
	});

	it("opens on the mounted Space it names", async () => {
		const { api, desktopId } = mounted();
		await openTerminalPanel(desktopId, { kind: "local", cwd: "/repo" });

		expect(mocks.standalone).toHaveBeenCalledWith(
			api,
			"/repo",
			undefined,
			undefined,
			desktopId,
			expect.any(Object),
		);
	});
});

describe("openDesktopInitialTerminal", () => {
	it("merges a StrictMode double mount of a local first terminal into one creation", async () => {
		const { api, desktopId } = mounted();
		focus({ source: "local", cwd: "/repo" });
		openDesktopInitialTerminal(desktopId, api);
		openDesktopInitialTerminal(desktopId, api);
		await vi.waitFor(() => expect(mocks.standalone).toHaveBeenCalled());

		expect(mocks.standalone).toHaveBeenCalledExactlyOnceWith(
			api,
			"/repo",
			undefined,
			undefined,
			desktopId,
			{ operationId: `term-${desktopId}` },
		);
	});

	it("absorbs a StrictMode double mount of a remote first terminal", () => {
		const { api, desktopId } = mounted();
		focus({ source: "ssh", hostId: "host-1", cwd: "/srv/repo" });
		openDesktopInitialTerminal(desktopId, api);
		openDesktopInitialTerminal(desktopId, api);

		expect(mocks.remote).toHaveBeenCalledExactlyOnceWith(
			expect.objectContaining({
				desktopId,
				hostId: "host-1",
				cwd: "/srv/repo",
			}),
		);
	});

	it("opens nothing in a Space the person asked to start empty", async () => {
		const { api, desktopId } = mounted();
		markDesktopStartsEmpty(desktopId);
		openDesktopInitialTerminal(desktopId, api);
		await Promise.resolve();

		expect(mocks.standalone).not.toHaveBeenCalled();
		expect(mocks.remote).not.toHaveBeenCalled();
	});
});

describe("createLocalTerminal", () => {
	const stopFence = {
		runnerPrincipal: "principal",
		runnerInstance: "runner",
		channelEpoch: "1",
		hostInstanceId: "host-instance",
		terminalEpoch: "epoch",
	};

	it("returns the managed Host's identity and fenced binding", async () => {
		const { api } = mounted();
		backend({ managed: true });
		mocks.managed.mockResolvedValue({
			idempotencyKey: "shell_term-cli",
			panelId: "pane-managed",
			session: {
				sessionId: "term-cli",
				workspaceId: "dure-local-shells-v1",
				stopFence,
			},
		});
		const receipt = await createLocalTerminal({
			api,
			desktopId: "space-from-reference",
			cwd: "/repo",
			position: { direction: "right" },
			sessionId: "term-cli",
		});

		expect(mocks.managed).toHaveBeenCalledExactlyOnceWith(
			api,
			"/repo",
			{ direction: "right" },
			undefined,
			"space-from-reference",
			"term-cli",
		);
		expect(receipt).toEqual({
			sessionId: "term-cli",
			panelId: "pane-managed",
			binding: expect.objectContaining({
				runtime: "hmux_managed_v1",
				sessionId: "term-cli",
				workspaceId: "dure-local-shells-v1",
				createIdempotencyKey: "shell_term-cli",
				stopFence,
			}),
		});
		expect(mocks.standalone).not.toHaveBeenCalled();
	});

	it("falls back to a standalone Host under the same reserved identity", async () => {
		const { api, desktopId } = mounted();
		backend({ managed: true });
		mocks.managed.mockRejectedValue(
			new Error("managed backend is unavailable"),
		);
		vi.spyOn(console, "warn").mockImplementation(() => {});
		const receipt = await createLocalTerminal({
			api,
			position: undefined,
			sessionId: "term-fallback",
		});

		expect(mocks.standalone).toHaveBeenCalledExactlyOnceWith(
			api,
			undefined,
			undefined,
			undefined,
			desktopId,
			{ operationId: "term-fallback" },
		);
		expect(receipt).toEqual({
			sessionId: "standalone-created",
			panelId: "pane-created",
			binding: expect.objectContaining({
				runtime: "hmux_standalone_v1",
				sessionId: "standalone-created",
				workspaceId: "workspace-created",
			}),
		});
	});

	it("names every cause with the request code when no backend can create the shell", async () => {
		const { api } = mounted();
		backend({ managed: true, standalone: false });
		mocks.managed.mockRejectedValue(
			new Error("working folder could not be read"),
		);
		vi.spyOn(console, "warn").mockImplementation(() => {});
		const failure = await createLocalTerminal({
			api,
			position: undefined,
		}).catch((error: unknown) => error);

		expect(failure).toBeInstanceOf(PaneCommandError);
		expect(failure).toMatchObject({
			code: "invalid_request",
			message: `working folder could not be read; ${t("terminal.failure.unavailable")}`,
		});
	});

	it.each([
		{
			cause: new PaneCommandError("pane_changed", "desktop was removed"),
			code: "pane_changed",
		},
		{ cause: new Error("shell executable was not found"), code: undefined },
	])(
		"keeps the last cause's pane command code: $code",
		async ({ cause, code }) => {
			const { api } = mounted();
			mocks.standalone.mockRejectedValue(cause);
			const failure = await createLocalTerminal({
				api,
				position: undefined,
			}).catch((error: unknown) => error);

			expect(failure).toBeInstanceOf(Error);
			expect((failure as Error).message).toBe(cause.message);
			expect((failure as Partial<PaneCommandError>).code).toBe(code);
		},
	);
});
