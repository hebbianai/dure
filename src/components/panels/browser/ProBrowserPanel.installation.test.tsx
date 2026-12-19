// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import type { IDockviewPanelProps } from "dockview-react";
import { useMemo, useState } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ProBrowserPanel } from "@/components/panels/browser/ProBrowserPanel";
import { chooseSelectValue } from "@/test/select";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@/lib/i18n", async (original) => ({
	...(await original<typeof import("@/lib/i18n")>()),
	t: (key: string) => key,
}));
vi.mock("@/components/workspace/usePaneFirstReveal", () => ({
	usePaneFirstReveal: () => true,
}));
vi.mock("@/components/workspace/WorkspaceRuntimeContext", () => ({
	useWorkspaceRuntimeActive: () => true,
}));
vi.mock("@/lib/workspace/pane/paneTitleOverrideStore", () => ({
	applyAutomaticPaneTitle: vi.fn(),
}));

const ADDRESS = "http://localhost:8000/";
const route = {
	schemaVersion: 1,
	profileId: "local",
	revision: `sha256:${"a".repeat(64)}`,
	backend: { id: "backend:one", generation: "generation:one" },
	target: { source: "local", hostId: "local" },
};
const resource = {
	resource_id: "browser:one",
	generation: "generation:one",
	workspace_id: "workspace:one",
};
/** Another browser on the same backend, on a page of its own. */
const other = { ...resource, resource_id: "browser:two" };

type Body = { kind: string } & Record<string, unknown>;
let requests: Body[];
/** What creating a Browser fails with; undefined once it works. */
let createFailure: string | undefined;
let install: Record<string, unknown>;
/** The state of the Browser there, before any install. */
let runtime: Record<string, unknown>;
/** Holds a create's or an install's answer back until it resolves. */
let createAnswer: Promise<void>;
let installAnswer: Promise<void>;

function controlOf(resource: typeof other) {
	const controller = requests
		.filter(
			(body) =>
				body.kind === "control" &&
				(body.resource as typeof other).resource_id === resource.resource_id,
		)
		.pop();
	return {
		resource,
		revision: "1",
		phase: "ready",
		controller: controller
			? { resource, controller_id: controller.controller_id, epoch: "1" }
			: null,
		requested_controller: null,
		in_flight: null,
		next_command_sequence: "1",
		current_page: pageOf(resource),
	};
}
const pageOf = (resource: typeof other) => ({
	resource,
	page_id: `page:${resource.resource_id}`,
	document_revision: "1",
});

function answer(body: Body): unknown {
	const named = JSON.stringify(body).includes(other.resource_id)
		? other
		: resource;
	const control = controlOf(named);
	const page = pageOf(named);
	const observation = {
		control,
		pages: [{ page, url: "about:blank", title: "", profile_id: "default" }],
	};
	switch (body.kind) {
		case "list":
			return {
				workspace_id: other.workspace_id,
				resources: [controlOf(other)],
			};
		case "runtime_status":
			return runtime;
		case "runtime_install":
			if (install.state === "ready") createFailure = undefined;
			return install;
		case "create":
			return { control };
		case "observe":
			return observation;
		case "control":
		case "control_state":
			return control;
		case "frame":
			return {
				page: body.page,
				mimeType: "image/jpeg",
				base64: "/9j/2Q==",
				viewport: { width: 400, height: 600, pixel_ratio: 1 },
			};
		case "action":
			return { response: { success: true, data: {} }, control, observation };
		default:
			throw new Error(`Unexpected Browser request: ${body.kind}`);
	}
}

beforeEach(() => {
	requests = [];
	createFailure = "browser_engine_not_installed";
	install = { state: "ready" };
	runtime = { state: "missing" };
	createAnswer = Promise.resolve();
	installAnswer = Promise.resolve();
	vi.stubGlobal(
		"Image",
		class {
			src = "";
			naturalWidth = 400;
			naturalHeight = 600;
			async decode() {}
		},
	);
	mocks.invoke.mockImplementation(async (command, { body }) => {
		if (command === "dure_backend_route_assert") return route;
		requests.push(body);
		if (body.kind === "runtime_install") await installAnswer;
		if (body.kind === "create") {
			await createAnswer;
			if (createFailure)
				throw {
					code: createFailure,
					message: "Untrusted backend diagnostic",
					details: { disposition: "terminal" },
				};
		}
		return {
			schemaVersion: 1,
			backendId: route.backend.id,
			backendGeneration: route.backend.generation,
			routeAuthority: route,
			result: {
				schemaVersion: 1,
				operation_id: body.operation_id ?? body.authority?.operation_id ?? null,
				replayed: false,
				result: answer(body),
			},
		};
	});
});
afterEach(() => {
	cleanup();
	vi.unstubAllGlobals();
	mocks.invoke.mockReset();
});

/** Shows or hides the pane, as another tab of its group would. */
let show: (visible: boolean) => void;

type Deliver = () => void;
/** The pane a link opened for ADDRESS. What it saves in its parameters comes
 *  back to it by a later render: at once, or when `held` hands it over. */
function OpenedPane({
	url = ADDRESS,
	held,
}: {
	url?: string;
	held?: Deliver[];
}) {
	const [params, setParams] = useState<Record<string, unknown>>({ url });
	const api = useMemo(() => {
		const listeners = new Set<() => void>();
		const pane = {
			id: "browser:main",
			isVisible: true,
			updateParameters(update: Record<string, unknown>) {
				const deliver = () =>
					setParams((current) => ({ ...current, ...update }));
				if (held) held.push(deliver);
				else deliver();
			},
			onDidVisibilityChange(listener: () => void) {
				listeners.add(listener);
				return { dispose: () => void listeners.delete(listener) };
			},
		};
		show = (visible) => {
			pane.isVisible = visible;
			for (const listener of listeners) listener();
		};
		return pane;
	}, []);
	return (
		<ProBrowserPanel
			{...({ api, params } as unknown as IDockviewPanelProps<{ url: string }>)}
		/>
	);
}

const settle = () => act(() => new Promise((done) => setTimeout(done, 50)));
/** What an empty pane asks as it connects. */
const CONNECTED = ["list", "runtime_status"];
const asked = () => requests.map(({ kind }) => kind);
const installButton = () =>
	screen.queryByRole("button", { name: "panels.browser.installRuntime" });
async function pressInstall() {
	await waitFor(() =>
		expect(installButton()).toHaveProperty("disabled", false),
	);
	fireEvent.click(installButton()!);
	await settle();
}

it.each([
	[{ state: "unsupported" }, "ipc.browser.platformUnavailable"],
	[{ state: "failed", code: "any" }, "ipc.browser.installationFailed"],
])("keeps saying why an install was refused: %o", async (refusal, words) => {
	install = refusal;
	render(<OpenedPane />);
	expect((await screen.findByRole("alert")).textContent).toBe(
		"ipc.browser.runtimeRequired",
	);

	await pressInstall();

	expect(screen.getByRole("alert").textContent).toBe(words);
	expect(asked()).toEqual([...CONNECTED, "create", "runtime_install"]);
});

it("opens the address it was opened for once the install is done", async () => {
	render(<OpenedPane />);

	await pressInstall();

	await waitFor(() =>
		expect(requests.find(({ kind }) => kind === "action")).toMatchObject({
			action: { kind: "navigate", url: ADDRESS },
		}),
	);
	expect(asked().filter((kind) => kind === "create")).toHaveLength(2);
	expect(screen.queryByRole("alert")).toBeNull();
});

/** The addresses the pane sent a browser to. */
const opened = () =>
	requests
		.filter(({ kind }) => kind === "action")
		.map(({ action }) => (action as { url?: string }).url);

async function finishInstallHidden() {
	let finish!: () => void;
	installAnswer = new Promise((resolve) => {
		finish = resolve;
	});
	render(<OpenedPane />);
	await pressInstall();
	act(() => show(false));
	finish();
	await settle();
	expect(opened()).toEqual([]);
}

it("opens the address when the pane is shown again after an install it was hidden for", async () => {
	await finishInstallHidden();

	act(() => show(true));
	await settle();

	expect(opened()).toEqual([ADDRESS]);
});

it("opens the later of two links when the first still waits for the pane", async () => {
	await finishInstallHidden();
	const later = "http://localhost:9000/";

	act(() => {
		window.dispatchEvent(
			new CustomEvent("browser-navigate:browser:main", { detail: later }),
		);
		show(true);
	});
	await settle();

	expect(opened()).toEqual([later]);
});

it("leaves a browser the person attached on its own page", async () => {
	let finish!: () => void;
	createFailure = undefined;
	createAnswer = new Promise((resolve) => {
		finish = resolve;
	});
	render(<OpenedPane />);
	await waitFor(() => expect(asked()).toContain("create"));
	act(() => show(false));
	finish();
	await settle();
	act(() => show(true));

	fireEvent.click(
		screen.getByRole("button", { name: "panels.browser.options" }),
	);
	await chooseSelectValue(
		await screen.findByRole("combobox", { name: "panels.browser.resource" }),
		other.resource_id,
	);
	await settle();
	fireEvent.click(
		screen.getByRole("button", { name: "panels.browser.takeControl" }),
	);
	await settle();

	expect(asked()).toContain("control");
	expect(opened()).toEqual([]);
});

it("keeps the refusal of a create when its own saved parameters arrive late", async () => {
	const held: Deliver[] = [];
	let refuse!: () => void;
	createAnswer = new Promise((resolve) => {
		refuse = resolve;
	});
	render(<OpenedPane held={held} />);
	await waitFor(() => expect(asked()).toEqual([...CONNECTED, "create"]));
	refuse();
	await screen.findByRole("alert");

	// The pending create, saved and since given up, then its removal.
	expect(held).toHaveLength(2);
	for (const deliver of held) {
		act(deliver);
		await settle();
	}

	expect(screen.getByRole("alert").textContent).toBe(
		"ipc.browser.runtimeRequired",
	);
	expect(asked()).toEqual([...CONNECTED, "create"]);
});

it.each(["about:blank", ADDRESS])(
	"says at once that this computer can't run the Browser, and offers no install: %s",
	async (url) => {
		runtime = { state: "unsupported" };
		render(<OpenedPane url={url} />);
		await settle();

		expect(screen.getByRole("alert").textContent).toBe(
			"ipc.browser.platformUnavailable",
		);
		expect(installButton()).toBeNull();
		expect(asked()).toEqual(CONNECTED);
	},
);
