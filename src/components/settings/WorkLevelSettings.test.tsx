// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, assert, expect, it, vi } from "vitest";
import { type WorkLevel, workLabel } from "@/lib/agents/launchMenu";
import { effortLabel } from "@/lib/agents/providerModels";
import type { WorkLevelView, WorkLists } from "@/lib/agents/workLevelChoices";
import { listOf, sentences, t } from "@/lib/i18n";
import { testDureBackendProfile, testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { openSelect } from "@/test/select";
import { validWorkLevels, type WorkLevelEditV1, type WorkLevelsV1 } from "../../../cli/lib/contracts/work-levels.mjs";
import { WorkLevelSettings } from "./WorkLevelSettings";

afterEach(cleanup);

const known = { providerId: "north", model: "one", effort: { kind: "fixed", value: "low" } };
const group = {
	providerId: "north",
	label: "North",
	models: [{
		value: "one", label: "First", efforts: ["low", "medium", "high"],
		auto: { kind: "auto", low: "medium", high: "high" },
	}],
} as const;
const catalog = { hard: [group], medium: [group], easy: [group] };
const suggestions = { medium: [known] };
const ready = { complete: true, pending: [], failed: [], unconfirmed: [] };
const suggestionResult = { ...ready, suggestions };
const medium = () => within(screen.getByRole("group", { name: workLabel("medium") }));
const open = (button: HTMLElement) => fireEvent.keyDown(button, { key: "Enter" });

const profiles = [testDureBackendProfile("local", "local"), testDureBackendProfile("studio", "ssh")]
	.map((profile) => ({ ...profile, storesWorkLevels: true } as const));
const local = testDureBackendRouteAuthority("desk", "1");
const server = testDureBackendRouteAuthority("studio-backend", "1", "studio");
const profileLabel = ({ id }: { id: string }) => id === "local" ? t("common.backend.thisComputer") : "Studio";

function LocalSettings({ saved, suggestions, catalog, onChange }: Pick<WorkLevelView, "catalog"> & {
	saved: WorkLists;
	suggestions: WorkLists;
	onChange(level: WorkLevel, change: WorkLevelEditV1["change"]): void;
}) {
	return <WorkLevelSettings
		profiles={[profiles[0]]} backendId="local" profileLabel={profileLabel} onBackendChange={vi.fn()} onRetry={vi.fn()}
		routeAuthority={local} view={{ routeAuthority: local, revision: 8, levels: saved, suggestionResult: { ...ready, suggestions }, catalog }}
		onChange={(authority, revision, level, change) => {
			expect(authority).toBe(local);
			expect(revision).toBe(8);
			onChange(level, change);
		}}
	/>;
}

it("has no extra step or computer name for a single supported computer", () => {
	render(<LocalSettings saved={{}} suggestions={suggestions} catalog={catalog} onChange={vi.fn()} />);
	expect(screen.queryByRole("combobox")).toBeNull();
	expect(screen.queryByText(t("common.backend.thisComputer"))).toBeNull();
	expect(medium().getByRole("button", { name: /First/ })).toBeTruthy();
});

const west = { ...group, providerId: "west", label: "West Lake", models: [{ ...group.models[0], label: "Second" }] };
const westChoice = { ...known, providerId: west.providerId };
const serverView: WorkLevelView = {
	routeAuthority: server, revision: 4, levels: { hard: [westChoice], easy: [] },
	suggestionResult: { ...ready, complete: false, unconfirmed: ["west"], suggestions: { medium: [known], easy: [known] } },
	catalog: { hard: [west], medium: [group, west], easy: [group] },
};

function showChecks(initial: WorkLevelView) {
	const save = vi.fn();
	const retry = vi.fn();
	const view = (data: WorkLevelView) => <WorkLevelSettings
		profiles={profiles} backendId={data.routeAuthority.profileId} profileLabel={profileLabel} onBackendChange={vi.fn()}
		routeAuthority={data.routeAuthority} view={data} onRetry={retry} onChange={save}
	/>;
	const mounted = render(view(initial));
	return { save, retry, show: (data: WorkLevelView) => mounted.rerender(view(data)) };
}

it("waits only on unset rows and describes the wait on every focusable trigger", () => {
	const pending = { ...serverView.suggestionResult, pending: ["north"], unconfirmed: [] };
	const { save, show } = showChecks({ ...serverView, suggestionResult: pending });
	const wait = t("work.launch.suggestionsWaiting", { providers: "North" });
	expect(screen.getByRole("status").textContent).toBe(wait);
	const buttons = medium().getAllByRole("button", { description: wait });
	expect(buttons).toHaveLength(2);
	for (const button of buttons) {
		expect(button.getAttribute("aria-disabled")).toBe("true");
		expect(button.hasAttribute("disabled")).toBe(false);
		open(button);
		fireEvent.pointerDown(button, { button: 0 });
		expect(screen.queryByRole("menu")).toBeNull();
	}
	const easy = within(screen.getByRole("group", { name: workLabel("easy") }));
	expect(easy.queryByText("First")).toBeNull();
	open(easy.getByRole("button", { name: t("work.launch.add", { level: workLabel("easy") }) }));
	expect(screen.getByRole("searchbox")).toBeTruthy();
	fireEvent.keyDown(screen.getByRole("searchbox"), { key: "Escape" });
	open(screen.getByRole("button", { name: /Second/ }));
	fireEvent.click(screen.getByRole("menuitem", { name: t("common.remove") }));
	expect(save).toHaveBeenCalledExactlyOnceWith(server, 4, "hard", { kind: "set", choices: [] }, undefined);
	show({ ...serverView, suggestionResult });
	expect(screen.queryByRole("status")).toBeNull();
	open(medium().getByRole("button", { name: /First/ }));
	expect(screen.getByRole("menu")).toBeTruthy();
	show({ ...serverView, suggestionResult: pending });
	expect(screen.queryByRole("menu")).toBeNull();
	expect(save).toHaveBeenCalledTimes(1);
});

it("does not suggest the local login's model on a server and requires a choice for that exact read", () => {
	const localView = { ...serverView, routeAuthority: local, suggestionResult: {
		...ready, suggestions: { medium: [known, westChoice] },
	} };
	const { save, show } = showChecks(localView);
	expect(medium().getByText("Second")).toBeTruthy();
	show(serverView);
	expect(medium().queryByText("Second")).toBeNull();
	const edit = t("work.launch.editWithout", { providers: "West Lake" });
	const notice = sentences([
		t("work.launch.signInUnconfirmedOnComputer", { providers: "West Lake", computer: "Studio" }),
		t("work.launch.unsetSuggestions"),
	]);
	expect(screen.getByRole("status").textContent).toBe(notice);
	expect(screen.queryByText(t("work.launch.retry"))).toBeNull();
	const unlock = () => fireEvent.click(screen.getByRole("button", { name: edit }));
	unlock();
	expect(screen.queryByText(edit)).toBeNull();
	expect(screen.getByRole("status").textContent).toBe(notice);
	open(medium().getByRole("button", { name: t("work.launch.add", { level: workLabel("medium") }) }));
	expect(screen.getByRole("menuitemradio", { name: "Second" })).toBeTruthy();
	fireEvent.keyDown(screen.getByRole("searchbox"), { key: "Escape" });
	expect(save).not.toHaveBeenCalled();
	show({ ...serverView, suggestionResult: { ...serverView.suggestionResult } });
	unlock();
	show(localView);
	show(serverView);
	unlock();
	open(medium().getByRole("button", { name: /First/ }));
	open(screen.getByRole("menuitem", { name: new RegExp(t("work.launch.effortLabel")) }));
	fireEvent.click(screen.getByRole("menuitemradio", { name: effortLabel("high") }));
	expect(save).toHaveBeenCalledExactlyOnceWith(server, 4, "medium", {
		kind: "set", choices: [{ ...known, effort: { kind: "fixed", value: "high" } }],
	}, serverView.suggestionResult);
	expect(save.mock.calls[0][4]).toBe(serverView.suggestionResult);
});

it("names both causes, retries failed reads without saving, then follows the fresh suggestions", () => {
	const partial = { ...serverView.suggestionResult, failed: ["north"], suggestions: {} };
	const { save, retry, show } = showChecks({ ...serverView, suggestionResult: partial });
	const computer = "Studio";
	expect(screen.getByRole("status").textContent).toBe(sentences([
		t("work.launch.signInUnconfirmedOnComputer", { providers: "West Lake", computer }),
		t("work.launch.suggestionsFailedOnComputer", { providers: "North", computer }),
		t("work.launch.unsetSuggestions"),
	]));
	expect(screen.getByText(t("work.launch.editWithout", { providers: listOf(["West Lake", "North"]) }))).toBeTruthy();
	fireEvent.click(screen.getByRole("button", { name: t("work.launch.retry") }));
	expect(retry).toHaveBeenCalledOnce();
	show(serverView);
	expect(screen.queryByText(t("work.launch.retry"))).toBeNull();
	expect(medium().getByText("First")).toBeTruthy();
	expect(save).not.toHaveBeenCalled();
});

it("names a lone server by its display label in the unavailable hint without adding a selector", () => {
	const levels = { medium: [{ ...known, model: "gone" }] };
	render(<WorkLevelSettings
		profiles={[profiles[1]]} backendId="studio" profileLabel={() => "Rendering desk"} onBackendChange={vi.fn()} onRetry={vi.fn()}
		routeAuthority={server} view={{ routeAuthority: server, revision: 4, levels, suggestionResult, catalog }}
		onChange={vi.fn()}
	/>);
	expect(screen.queryByRole("combobox")).toBeNull();
	const name = { computer: "Rendering desk" };
	expect(medium().getByText(t("work.launch.unavailableHintOnComputer", name))).toBeTruthy();
	const reason = t("work.launch.unavailableOnComputer", name);
	open(medium().getByRole("button", { description: reason }));
	expect(within(screen.getByRole("menu")).getByText(reason)).toBeTruthy();
});

it("saves against the selected server's document revision even when its level revision is older", () => {
	const change = vi.fn();
	const select = vi.fn();
	const localView = {
		schemaVersion: 1, revision: 4, levelRevisions: { hard: 0, medium: 0, easy: 4 }, levels: {},
		routeAuthority: local, suggestionResult, catalog,
	};
	const future = { ...known, effort: { kind: "adaptive", curve: [1, 2] }, detail: { flags: [1] } };
	const remoteView = {
		schemaVersion: 1, revision: 4, levelRevisions: { hard: 4, medium: 2, easy: 0 }, levels: { medium: [future, known] },
		routeAuthority: server, suggestionResult: { ...ready, suggestions: {} },
		catalog: { ...catalog, medium: [{ ...group, models: [{ ...group.models[0], label: "Second" }] }] },
	};
	const shared = { profiles, profileLabel, onRetry: vi.fn(), onBackendChange: select, onChange: change };
	const mounted = render(<WorkLevelSettings {...shared} backendId="local" routeAuthority={local} view={localView} />);
	expect(medium().getByText("First")).toBeTruthy();
	openSelect(screen.getByRole("combobox", { name: t("settings.recovery.server") }));
	fireEvent.click(screen.getByRole("option", { name: "Studio" }));
	expect(select).toHaveBeenCalledExactlyOnceWith("studio");
	const show = (view?: WorkLevelView) => mounted.rerender(
		<WorkLevelSettings {...shared} backendId="studio" routeAuthority={server} view={view} />,
	);
	show(localView);
	expect(screen.getAllByRole("group", { busy: true })).toHaveLength(3);
	expect(screen.queryByText("First")).toBeNull();
	expect(screen.queryByRole("button")).toBeNull();
	show(remoteView);
	expect(medium().getByText(t("work.launch.unavailableHintOnComputer", { computer: "Studio" }))).toBeTruthy();
	expect(screen.queryByText(t("work.launch.unavailableHint"))).toBeNull();
	open(medium().getByRole("button", { name: `Second ${effortLabel("low")}` }));
	open(screen.getByRole("menuitem", { name: new RegExp(t("work.launch.effortLabel")) }));
	fireEvent.click(screen.getByRole("menuitemradio", { name: effortLabel("high") }));
	expect(change).toHaveBeenCalledExactlyOnceWith(server, 4, "medium", {
		kind: "set", choices: [future, { ...known, effort: { kind: "fixed", value: "high" } }],
	}, undefined);
	expect(localView.levels).toEqual({});
	expect(remoteView.levels.medium).toEqual([future, known]);
});

it("discards a draft on revision or route changes, including another backend behind the same profile", () => {
	const change = vi.fn();
	const view = { routeAuthority: server, revision: 4, levels: {}, suggestionResult, catalog };
	const shared = { profiles, backendId: "studio", profileLabel, onRetry: vi.fn(), onBackendChange: vi.fn(), onChange: change };
	const mounted = render(<WorkLevelSettings {...shared} routeAuthority={server} view={view} />);
	const edit = () => open(medium().getByRole("button", { name: /First/ }));
	edit();
	expect(screen.getByRole("menu")).toBeTruthy();
	mounted.rerender(<WorkLevelSettings {...shared} routeAuthority={server} view={{ ...view, revision: 5 }} />);
	expect(screen.queryByRole("menu")).toBeNull();
	edit();
	const next = testDureBackendRouteAuthority("studio-backend", "2", "studio");
	mounted.rerender(<WorkLevelSettings {...shared} routeAuthority={next} view={view} />);
	expect(screen.queryByRole("menu")).toBeNull();
	expect(screen.queryByText("First")).toBeNull();
	expect(change).not.toHaveBeenCalled();
});

it("shows one offline line for the selected host and never offers a local fallback on an unsupported host", () => {
	const shared = { profiles, backendId: "studio", profileLabel, onRetry: vi.fn(), onBackendChange: vi.fn(), onChange: vi.fn() };
	const view = { routeAuthority: local, revision: 4, levels: {}, suggestionResult, catalog };
	const mounted = render(<WorkLevelSettings {...shared} failedProfileId="studio" view={view} />);
	expect(screen.getByRole("status").textContent).toBe(t("settings.agents.offline", { computer: "Studio" }));
	expect(screen.queryByRole("group")).toBeNull();
	expect(screen.queryByText(t("work.launch.hint"))).toBeNull();
	mounted.rerender(<WorkLevelSettings {...shared} profiles={[profiles[0]]} view={view} />);
	expect(mounted.container.childElementCount).toBe(0);
});

it.each(["single", "mixed"])("names the service once in a %s catalog without offering an effort it cannot save", (state) => {
	const save = vi.fn();
	const services = [{
		...group, models: [{ ...group.models[0], efforts: [], auto: undefined }],
		catalogIssue: { failure: "version_unsupported", allowCustomModel: true },
	}] as const;
	render(<LocalSettings
		saved={{ medium: [known] }}
		suggestions={{}}
		catalog={{ ...catalog, medium: state === "single" ? services : [
			...services, { ...group, providerId: "east", label: "East", models: [] },
		] }}
		onChange={save}
	/>);
	expect(medium().getByText(t("work.launch.unavailableHint"))).toBeTruthy();
	open(medium().getByRole("button", { name: t("work.launch.add", { level: workLabel("medium") }) }));
	fireEvent.change(screen.getByRole("searchbox"), { target: { value: "one" } });
	const north = screen.getByRole("group", { name: "North" });
	const named = t("work.launch.catalogUpdate", { provider: "North" });
	if (state === "single") {
		expect(north.textContent).toBe(named);
	} else {
		expect(within(north).getByText("North")).toBeTruthy();
		expect(within(north).getByText(t("work.launch.catalogGroupUpdate"))).toBeTruthy();
		expect(north.textContent).not.toContain(named);
	}
	expect(screen.queryByRole("menuitemradio")).toBeNull();
	expect(save).not.toHaveBeenCalled();
});

it("saves a typed model only with an effort the catalog supplies for that exact service and name", () => {
	const save = vi.fn();
	const services = [{
		...group, catalogIssue: { failure: "version_unsupported", allowCustomModel: true },
	}] as const;
	render(<LocalSettings
		saved={{}} suggestions={{}} catalog={{ ...catalog, medium: services }} onChange={save}
	/>);
	open(medium().getByRole("button", { name: t("work.launch.add", { level: workLabel("medium") }) }));
	const search = screen.getByRole("searchbox");
	fireEvent.change(search, { target: { value: "other" } });
	expect(screen.queryByRole("menuitemradio")).toBeNull();
	fireEvent.change(search, { target: { value: "one" } });
	fireEvent.click(screen.getByRole("menuitemradio", { name: t("work.launch.useModel", { model: "one" }) }));
	expect(save).not.toHaveBeenCalled();
	fireEvent.click(screen.getByRole("menuitemradio", { name: effortLabel("low") }));
	expect(save).toHaveBeenCalledExactlyOnceWith("medium", { kind: "set", choices: [known] });
});

it("does not mistake a future effort for a fixed choice with the same value", () => {
	const save = vi.fn();
	const future = { ...known, effort: { kind: "adaptive", value: "high", curve: [1, 3] } };
	render(<LocalSettings saved={{ medium: [future] }} suggestions={{}} catalog={catalog} onChange={save} />);
	open(medium().getByRole("button", { description: t("work.launch.unavailable") }));
	open(screen.getByRole("menuitem", { name: new RegExp(t("work.launch.effortLabel")) }));
	expect(screen.getByRole("menuitemradio", { name: effortLabel("high") }).getAttribute("aria-checked")).toBe("false");
	expect(screen.queryByRole("menuitemradio", { checked: true })).toBeNull();
	expect(save).not.toHaveBeenCalled();
});

it("saves an edit in the same level without rewriting unavailable services, models or efforts", async () => {
	const unknown = [
		{ ...known, providerId: "future", detail: { flags: [1] } },
		{ ...known, model: "gone" },
		{ ...known, effort: { kind: "fixed", value: "future" } },
		{ ...known, effort: { kind: "auto", low: "low", high: "future" } },
		{ ...known, effort: { kind: "adaptive", curve: [1, 3], extra: { future: true } } },
	];
	const editable = { ...known, futureOption: { detail: true } };
	const entries = [...unknown.slice(0, 2), editable, ...unknown.slice(2)];
	const document = {
		schemaVersion: 1, revision: 8, levelRevisions: { hard: 8, medium: 5, easy: 0, future: 1 },
		levels: { hard: [known], medium: entries, future: [unknown[0]] }, extra: { preserve: true },
	};
	const saved: unknown = JSON.parse(JSON.stringify(document));
	assert(validWorkLevels(saved));
	const save = vi.fn();
	const view = (data: WorkLevelsV1) => <WorkLevelSettings
		profiles={[profiles[0]]} backendId="local" profileLabel={profileLabel} onBackendChange={vi.fn()} onRetry={vi.fn()}
		routeAuthority={local} view={{ ...data, routeAuthority: local, suggestionResult, catalog }} onChange={save}
	/>;
	const mounted = render(view(saved));
	expect(save).not.toHaveBeenCalled();
	expect(medium().getAllByText(t("work.launch.unavailableHint"))).toHaveLength(1);
	expect(medium().getAllByRole("button", { description: t("work.launch.unavailable") })).toHaveLength(unknown.length);
	expect(medium().getByRole("button", { name: /future · one/ }).textContent).not.toContain(t("work.launch.unavailable"));
	open(medium().getByRole("button", { name: `First ${effortLabel("low")}` }));
	open(screen.getByRole("menuitem", { name: new RegExp(t("work.launch.effortLabel")) }));
	fireEvent.click(await screen.findByRole("menuitemradio", { name: effortLabel("high") }));
	const expected = [...entries];
	expected[2] = { ...editable, effort: { kind: "fixed", value: "high" } };
	expect(save).toHaveBeenCalledExactlyOnceWith(local, 8, "medium", { kind: "set", choices: expected }, undefined);
	const submitted = JSON.parse(JSON.stringify(save.mock.calls[0][3].choices));
	expect(submitted).toStrictEqual(expected);
	expect(saved).toStrictEqual(document);
	const updated = {
		...saved, revision: 9, levelRevisions: { ...saved.levelRevisions, medium: 9 },
		levels: { ...saved.levels, medium: submitted },
	};
	expect(validWorkLevels(updated)).toBe(true);
	mounted.rerender(view(updated));
	expect(medium().getAllByRole("button", { description: t("work.launch.unavailable") })).toHaveLength(unknown.length);
	open(medium().getByRole("button", { name: /future · one/ }));
	expect(within(screen.getByRole("menu")).getByText(t("work.launch.unavailable"))).toBeTruthy();
	expect(screen.getByRole("menuitem", { name: t("common.remove") })).toBeTruthy();
});

it("reads suggestions without saving them, keeps a deliberate empty level and resets just that level", () => {
	const save = vi.fn();
	const view = (saved: WorkLists) => <LocalSettings saved={saved} catalog={catalog} suggestions={suggestions} onChange={save} />;
	const mounted = render(view({}));
	expect(save).not.toHaveBeenCalled();
	open(medium().getByRole("button", { name: /First/ }));
	fireEvent.click(screen.getByRole("menuitem", { name: t("common.remove") }));
	expect(save).toHaveBeenCalledExactlyOnceWith("medium", { kind: "set", choices: [] });
	mounted.rerender(view({ medium: [] }));
	expect(medium().queryByRole("button", { name: /First/ })).toBeNull();
	fireEvent.click(medium().getByRole("button", { name: t("work.launch.reset") }));
	expect(save).toHaveBeenLastCalledWith("medium", { kind: "reset" });
});

it("offers the suggestion only when the saved choices differ, including the Auto range", () => {
	const suggested = { ...known, effort: { kind: "auto", low: "low", high: "high" } };
	const view = (low: string) => <LocalSettings
		saved={{ medium: [{ ...known, effort: { high: "high", low, kind: "auto" } }] }}
		catalog={catalog} suggestions={{ medium: [suggested] }} onChange={vi.fn()}
	/>;
	const mounted = render(view("low"));
	const reset = () => medium().queryByRole("button", { name: t("work.launch.reset") });
	expect(reset()).toBeNull();
	mounted.rerender(view("medium"));
	expect(reset()).toBeTruthy();
});

it("lets a person add a catalog model outside the suggestions and explicitly choose Auto effort", async () => {
	const save = vi.fn();
	render(<LocalSettings saved={{}} catalog={catalog} suggestions={suggestions} onChange={save} />);
	open(screen.getByRole("button", { name: t("work.launch.add", { level: workLabel("easy") }) }));
	fireEvent.click(await screen.findByRole("menuitemradio", { name: "First" }));
	expect(save).not.toHaveBeenCalled();
	expect(document.activeElement).toBe(screen.getByRole("menuitemradio", { name: t("settings.general.defaultProvider.auto") }));
	fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
	expect(document.activeElement).toBe(screen.getByRole("searchbox"));
	fireEvent.click(screen.getByRole("menuitemradio", { name: "First" }));
	fireEvent.click(screen.getByRole("menuitemradio", { name: t("settings.general.defaultProvider.auto") }));
	expect(save).toHaveBeenCalledExactlyOnceWith("easy", {
		kind: "set", choices: [{ ...known, effort: group.models[0].auto }],
	});
});

it("edits the model in the second quota group of the same provider", () => {
	const second = {
		...group, quotaGroup: "Wind",
		models: [{ ...group.models[0], value: "two", label: "Breeze" }],
	};
	const choices = [{ ...known, model: "two" }];
	const save = vi.fn();
	render(<LocalSettings
		saved={{ medium: choices }} suggestions={{}}
		catalog={{ ...catalog, medium: [{ ...group, quotaGroup: "River" }, second] }}
		onChange={save}
	/>);
	open(medium().getByRole("button", { name: /Breeze/ }));
	open(screen.getByRole("menuitem", { name: new RegExp(t("work.launch.effortLabel")) }));
	fireEvent.click(screen.getByRole("menuitemradio", { name: effortLabel("high") }));
	expect(save).toHaveBeenCalledExactlyOnceWith("medium", {
		kind: "set", choices: [{ ...choices[0], effort: { kind: "fixed", value: "high" } }],
	});
});
