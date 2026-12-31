// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type { LaunchCatalog } from "@/lib/agents/launchCatalogs";
import { launchFieldLabel, workLabel } from "@/lib/agents/launchMenu";
import { effortLabel } from "@/lib/agents/providerModels";
import { testDureBackendProfile, testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { openSelect } from "@/test/select";
import { useStore } from "@/store";
import { expectedProviders } from "@/components/agents/useLaunchCatalogs";
import { AgentSettings } from "./GeneralPage";
import { WorkLevelEditor } from "./WorkLevelEditor";

const api = vi.hoisted(() => ({ invoke: vi.fn(), profiles: vi.fn(), route: vi.fn(), catalog: vi.fn() }));
vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...await original<typeof import("@/lib/ipc/dureBackendProfiles")>(),
	listDureBackendProfiles: api.profiles,
}));
vi.mock("@/lib/ipc/dureBackend", async (original) => ({
	...await original<typeof import("@/lib/ipc/dureBackend")>(),
	resolveSelectedDureBackendRouteAuthority: api.route,
}));
vi.mock("@/lib/ipc/dureWorkLevels", async (original) => {
	const ipc = await original<typeof import("@/lib/ipc/dureWorkLevels")>();
	return { ...ipc, createWorkLevelsClient: () => ipc.createWorkLevelsClient(api.invoke) };
});
vi.mock("@/lib/agents/launchCatalogs", async (original) => ({
	...await original<typeof import("@/lib/agents/launchCatalogs")>(),
	readLaunchCatalogs: api.catalog,
}));

const local = testDureBackendRouteAuthority("desk", "a");
const server = testDureBackendRouteAuthority("studio", "b", "studio");
const profile = (route: typeof local) =>
	testDureBackendProfile(route.profileId, route.target.source, { storesWorkLevels: true });
const [provider] = expectedProviders;
const unknown = [
	{ providerId: "future", model: "cloud-3", effort: { kind: "fixed", value: "high" } },
	{ providerId: provider, model: "retired", effort: { kind: "fixed", value: "low" } },
	{ providerId: provider, model: "birch", effort: { kind: "fixed", value: "extended" } },
	{ providerId: provider, model: "ash", effort: { kind: "adaptive", params: [1, 3] }, extra: true },
];
const known = { providerId: provider, model: "aspen", effort: { kind: "fixed", value: "high" } };
function reply(routeAuthority: typeof local, medium = [...unknown, known], revision = 4) {
	return {
		schemaVersion: 1, routeAuthority,
		backendId: routeAuthority.backend.id, backendGeneration: routeAuthority.backend.generation,
		result: {
			schemaVersion: 1, conflict: false,
			document: { schemaVersion: 1, revision, levelRevisions: { hard: 0, medium: revision, easy: 1 },
				levels: { medium, easy: [] } },
		},
	};
}
function catalog(routeAuthority: typeof local, id: typeof provider): LaunchCatalog[] {
	const login = { providerId: id, routeAuthority, referenceId: null, credentialGeneration: null, current: true };
	if (id !== provider) return [{ provider: id, accountName: "", read: { login, result: { state: "failed" } } }];
	return [{
		provider, accountName: "",
		catalog: { models: ["aspen", "birch", "ash"].map((value) => ({
			value, displayName: value.toUpperCase(), supportsEffort: true, supportedEffortLevels: ["low", "high"],
		})) },
		read: { login, result: { state: "answered", observed: login, workLevels: { state: "unavailable", reason: "unconfirmed" } } },
	}];
}

beforeEach(() => {
	vi.clearAllMocks();
	api.profiles.mockResolvedValue([profile(local), profile(server)]);
	api.route.mockImplementation(async (id) => id === "local" ? local : server);
	api.catalog.mockImplementation(async (route, id) => catalog(route, id));
});
afterEach(cleanup);
const medium = () => within(screen.getByRole("group", { name: workLabel("medium") }));
const open = (item: HTMLElement) => fireEvent.keyDown(item, { key: "Enter" });

it("mounts only storage-capable computers below New agents, including a storage-only host", async () => {
	api.profiles.mockResolvedValue([
		{ ...profile(server), protocolSupported: false }, { ...profile(server), storesWorkLevels: undefined }, profile(local),
	]);
	api.invoke.mockResolvedValue(reply(local));
	const agents = useStore.getState().agents;
	render(<AgentSettings />);
	const heading = await screen.findByText(t("work.launch.title"));
	expect(screen.getByText(t("settings.agents.new")).compareDocumentPosition(heading))
		.toBe(Node.DOCUMENT_POSITION_FOLLOWING);
	expect(screen.queryByRole("combobox", { name: t("settings.recovery.server") })).toBeNull();
	await screen.findByText("ASPEN");
	expect(api.catalog.mock.calls.map(([, id]) => id)).toEqual(expectedProviders);
	expect(api.invoke).toHaveBeenCalledOnce();
	expect(useStore.getState().agents).toBe(agents);
});

it("keeps a saved row open while another provider finishes its lookup", async () => {
	let finish!: (value: LaunchCatalog[]) => void;
	api.catalog.mockImplementation(async (route, id) => id === expectedProviders[1]
		? new Promise<LaunchCatalog[]>((resolve) => { finish = resolve; }) : catalog(route, id));
	api.invoke.mockResolvedValue(reply(local));
	render(<WorkLevelEditor />);
	await screen.findByText("ASPEN");
	open(medium().getByRole("button", { name: /ASPEN/ }));
	open(screen.getByRole("menuitem", { name: launchFieldLabel("effort") }));
	const selected = screen.getByRole("menuitemradio", { name: effortLabel("high") });
	await act(async () => finish(catalog(local, expectedProviders[1])));
	expect(screen.getByRole("menuitemradio", { name: effortLabel("high") })).toBe(selected);
	expect(api.invoke).toHaveBeenCalledOnce();
});

it("ignores a late local read and saves the complete server row including every unfamiliar entry", async () => {
	let finish!: (value: unknown) => void;
	api.invoke.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }))
		.mockResolvedValueOnce(reply(server));
	render(<WorkLevelEditor />);
	await waitFor(() => expect(api.invoke).toHaveBeenCalledOnce());
	openSelect(screen.getByRole("combobox", { name: t("settings.recovery.server") }));
	fireEvent.click(screen.getByRole("option", { name: "studio" }));
	await screen.findByText("ASPEN");
	await act(async () => finish(reply(local, [])));
	expect(api.catalog.mock.calls.every(([target]) => target.profileId === server.profileId)).toBe(true);
	expect(api.catalog.mock.calls.map(([, id]) => id)).toEqual(expectedProviders);
	const row = medium();
	for (const word of ["future", "retired", "extended", "adaptive"]) expect(row.getByText(new RegExp(word, "i"))).toBeTruthy();
	expect(api.invoke).toHaveBeenCalledTimes(2);
	const low = { ...known, effort: { kind: "fixed", value: "low" } };
	api.invoke.mockResolvedValueOnce(reply(server, [...unknown, low], 5));
	open(row.getByRole("button", { name: /ASPEN/ }));
	open(screen.getByRole("menuitem", { name: launchFieldLabel("effort") }));
	fireEvent.click(screen.getByRole("menuitemradio", { name: effortLabel("low") }));
	await waitFor(() => expect(api.invoke).toHaveBeenCalledTimes(3));
	expect(api.invoke).toHaveBeenLastCalledWith("dure_backend_request", {
		route: { kind: "exact", authority: server }, operation: "work_levels.put",
		body: { schemaVersion: 1, expectedRevision: 4, level: "medium", change: { kind: "set", choices: [...unknown, low] } },
	});
	await waitFor(() => expect(medium().getByRole("button", { name: /ASPEN/ }).textContent).toContain(effortLabel("low")));
	expect(api.catalog).toHaveBeenCalledTimes(expectedProviders.length);
});
