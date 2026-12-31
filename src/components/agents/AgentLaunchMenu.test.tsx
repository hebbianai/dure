// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { choiceDescription, type LaunchModelGroup, launchFieldLabel, workLabel } from "@/lib/agents/launchMenu";
import { effortLabel } from "@/lib/agents/providerModels";
import { momentLabel } from "@/lib/ui/moment";
import { t } from "@/lib/i18n";
import { AgentLaunchMenu, type AgentLaunchMenuProps } from "./AgentLaunchMenu";
import { LaunchEffortOptions, LaunchModelList, LaunchOption, LaunchPermissionOptions, LaunchWorkOptions } from "./LaunchMenuOptions";

afterEach(cleanup);

const current = (value: string) => ({ value, content: <LaunchOption label={value} checked onSelect={vi.fn()} /> });
const label = (field: Parameters<typeof launchFieldLabel>[0]) => new RegExp(`^${launchFieldLabel(field)}`);
const open = (element: HTMLElement) => fireEvent.keyDown(element, { key: "Enter" });

const oldVersion: LaunchModelGroup = {
	providerId: "north", label: "North", models: [],
	catalogIssue: { failure: "version_unsupported", allowCustomModel: true },
};

function openModels(groups: readonly LaunchModelGroup[], sideBySide = false) {
	const pick = vi.fn();
	const view = (options: readonly LaunchModelGroup[]) => (
		<AgentLaunchMenu surface="running" model="Cedar" rows={{
			model: {
				value: "Cedar",
				content: <LaunchModelList groups={options} onSelect={(provider, model) => pick(provider, model)} />,
			},
		}} />
	);
	const mounted = render(view(groups));
	open(screen.getByRole("button"));
	if (sideBySide) {
		const menu = screen.getByRole("menu");
		vi.spyOn(menu, "getBoundingClientRect").mockReturnValue(new DOMRect(8, 100, 320, 120));
		fireEvent(window, new Event("resize"));
	}
	fireEvent.keyDown(screen.getByRole("menuitem", { name: label("model") }), { key: "ArrowRight" });
	const search = screen.getByRole("searchbox");
	const type = (value: string) => fireEvent.change(search, { target: { value } });
	return { pick, search, type, update: (next: readonly LaunchModelGroup[]) => mounted.rerender(view(next)) };
}

it.each(["single", "mixed"])("starts keyboard entry in search in a side menu for a %s catalog", (state) => {
	const other = { providerId: "east", label: "East", models: [{ value: "one", label: "Cedar" }] };
	const { search, type } = openModels(state === "mixed" ? [other, oldVersion] : [oldVersion], true);
	expect(screen.getAllByRole("menu")).toHaveLength(2);
	expect(document.activeElement).toBe(search);
	type("Peak");
	fireEvent.keyDown(search, { key: "ArrowDown" });
	expect(document.activeElement).toBe(screen.getByRole("menuitemradio", { name: t("work.launch.useModel", { model: "Peak" }) }));
});

it("uses the same search and selection command for a valid typed model on an older version", () => {
	const { search, type, pick } = openModels([oldVersion]);
	expect(screen.getByText(t("work.launch.catalogVersion", { provider: "North" }))).toBeTruthy();
	expect(screen.queryByText(t("common.noResults"))).toBeNull();
	expect(screen.queryByRole("menuitemradio")).toBeNull();
	type("bad name");
	expect(screen.getByRole("status").textContent).toBe(t("agents.catalog.customModelInvalid"));
	expect(screen.queryByRole("menuitemradio")).toBeNull();
	type("   ");
	expect(screen.queryByRole("menuitemradio")).toBeNull();
	const model = "Team/Model-4.6:fast[1m]";
	type(` ${model} `);
	const use = screen.getByRole("menuitemradio", { name: t("work.launch.useModel", { model }) });
	fireEvent.keyDown(search, { key: "ArrowDown", isComposing: true });
	expect(document.activeElement).not.toBe(use);
	fireEvent.keyDown(search, { key: "ArrowDown" });
	expect(document.activeElement).toBe(use);
	fireEvent.click(use);
	expect(pick).toHaveBeenCalledExactlyOnceWith("north", model);
	expect(screen.queryByRole("dialog")).toBeNull();
});

it("keeps the reason and typed choice under their service alongside other services' matches", () => {
	const { type, pick } = openModels([
		{ providerId: "east", label: "East", models: [{ value: "one", label: "Cedar" }] },
		{ ...oldVersion, usage: { accountName: "Home", leftPercent: 71 } },
	]);
	type("Cedar");
	const north = within(screen.getByRole("group", { name: "North" }));
	const east = within(screen.getByRole("group", { name: "East" }));
	expect(north.getByText("North")).toBeTruthy();
	expect(north.getByText(`Home · ${t("work.launch.left", { percent: 71 })}`)).toBeTruthy();
	expect(north.getByText(t("work.launch.catalogGroupVersion"))).toBeTruthy();
	expect(north.getByRole("menuitemradio", { name: t("work.launch.useModel", { model: "Cedar" }) })).toBeTruthy();
	fireEvent.click(east.getByRole("menuitemradio", { name: "Cedar" }));
	expect(pick).toHaveBeenCalledExactlyOnceWith("east", "one");
});

it("drops a previous account balance from a group that needs sign-in", () => {
	openModels([{ ...oldVersion, usage: { accountName: "Home", leftPercent: 88 },
		catalogIssue: { failure: "not_signed_in", onSignIn: vi.fn() } },
		{ providerId: "east", label: "East", models: [{ value: "one", label: "Cedar" }] }]);
	const group = within(screen.getByRole("group", { name: "North" }));
	expect(group.queryByText(/88%/)).toBeNull();
	expect(group.getByRole("menuitem")).toBeTruthy();
});

it("replaces typed entry and stale choices with the sign-in action when a login disappears", () => {
	const signIn = vi.fn();
	const { search, type, pick, update } = openModels([oldVersion]);
	type("Cedar");
	update([{
		...oldVersion, models: [{ value: "one", label: "Cedar" }],
		catalogIssue: { failure: "not_signed_in", onSignIn: signIn },
	}]);
	expect(screen.queryByRole("menuitemradio")).toBeNull();
	const login = screen.getByRole("menuitem", { name: t("agents.catalog.signInToProvider", { provider: "North" }) });
	fireEvent.keyDown(search, { key: "ArrowDown" });
	expect(document.activeElement).toBe(login);
	fireEvent.keyDown(login, { key: "ArrowUp" });
	expect(document.activeElement).toBe(search);
	fireEvent.click(login);
	expect(signIn).toHaveBeenCalledOnce();
	expect(pick).not.toHaveBeenCalled();
});

it("respects the owner's manual-entry capability and a full quota even with valid text", () => {
	const { type, update, pick } = openModels([{
		...oldVersion, catalogIssue: { failure: "version_unsupported", allowCustomModel: false },
	}]);
	type("Cedar");
	expect(screen.queryByRole("menuitemradio")).toBeNull();
	expect(screen.getByText(t("work.launch.catalogUpdate", { provider: "North" }))).toBeTruthy();
	update([{ ...oldVersion, usage: { accountName: "Home", fullUntilMs: Date.now() + 60000 } }]);
	const full = screen.getByRole("menuitemradio");
	expect(full.hasAttribute("data-disabled")).toBe(true);
	fireEvent.click(full);
	expect(pick).not.toHaveBeenCalled();
});

function launch() {
	const pick = vi.fn();
	const high = effortLabel("high");
	const medium = effortLabel("medium");
	const props: AgentLaunchMenuProps = {
		surface: "new",
		choice: "medium",
		model: "Cedar",
		effort: medium,
		rows: {
			work: {
				value: workLabel("medium"),
				content: <LaunchWorkOptions
					level="medium"
					previews={{ hard: { label: "Elm" }, medium: { label: "Cedar" }, easy: { label: "Pine" } }}
					onSelect={(value) => pick("work", value)}
				/>,
			},
			model: {
				value: "Cedar",
				content: <LaunchModelList
					groups={["North", "East"].map((name) => ({
						label: name, providerId: name, models: [{ value: "one", label: "Cedar" }],
					}))}
					selected={{ providerId: "North", model: "one" }}
					auto={{ onSelect: () => pick("auto") }}
					onSelect={(provider, model) => pick("model", provider, model)}
				/>,
			},
			effort: {
				value: medium,
				content: <LaunchEffortOptions
					value={null}
					auto={{ current: "medium" }}
					options={[{ value: "high", label: high }]}
					onSelect={(effort) => pick("effort", effort)}
				/>,
			},
			account: {
				value: "Home",
				content: <LaunchOption label="Work login" checked={false} onSelect={() => pick("account", "other")} />,
			},
			computer: current("Studio"),
			permissions: current(t("agents.chat.permissionDefault")),
		},
	};
	return { props, pick };
}

it("describes each kind to the keyboard and backs out a single level", () => {
	const { props, pick } = launch();
	render(<AgentLaunchMenu {...props} />);
	open(screen.getByRole("button"));
	expect(screen.getByText(choiceDescription("medium")!)).toBeTruthy();
	open(screen.getByRole("menuitem", { name: label("work") }));
	const option = screen.getByRole("menuitemradio", { name: new RegExp(workLabel("easy")) });
	const id = option.getAttribute("aria-describedby");
	expect(document.getElementById(id!)?.textContent).toBe(choiceDescription("easy"));
	fireEvent.keyDown(option, { key: "ArrowLeft" });
	expect(screen.getByRole("menuitem", { name: label("work") })).toBe(document.activeElement);
	expect(pick).not.toHaveBeenCalled();
});

it("filters by service without mistaking identical model IDs for the current choice", () => {
	const { props, pick } = launch();
	render(<AgentLaunchMenu {...props} />);
	open(screen.getByRole("button"));
	open(screen.getByRole("menuitem", { name: label("model") }));
	expect(screen.getAllByRole("menuitemradio", { checked: true })).toHaveLength(1);
	const search = screen.getByRole("searchbox");
	fireEvent.change(search, { target: { value: "east" } });
	const east = screen.getByRole("menuitemradio", { checked: false });
	fireEvent.keyDown(search, { key: "ArrowDown" });
	expect(document.activeElement).toBe(east);
	fireEvent.click(east);
	expect(pick).toHaveBeenCalledExactlyOnceWith("model", "East", "one");
});

it("emits one effort and account edit for this composer and keeps the running surface independent", () => {
	const { props, pick } = launch();
	const running = launch();
	const runningMenu = <AgentLaunchMenu {...running.props} choice={null} model="Pine" surface="running" />;
	const view = (next: AgentLaunchMenuProps) => (
		<>
			<div data-testid="new"><AgentLaunchMenu {...next} /></div>
			<div data-testid="running">{runningMenu}</div>
		</>
	);
	const mounted = render(view(props));
	const composer = within(screen.getByTestId("new"));
	const trigger = () => composer.getByRole("button", { name: t("work.new.runSettings") });
	open(trigger());
	open(screen.getByRole("menuitem", { name: label("effort") }));
	const high = effortLabel("high");
	fireEvent.click(screen.getByRole("menuitemradio", { name: high }));
	open(trigger());
	open(screen.getByRole("menuitem", { name: label("account") }));
	fireEvent.click(screen.getByRole("menuitemradio", { name: "Work login" }));
	expect(pick.mock.calls).toEqual([["effort", "high"], ["account", "other"]]);
	mounted.rerender(view({
		...props, effort: high, rows: {
			...props.rows,
			effort: { ...props.rows.effort!, beside: high },
			account: { ...props.rows.account!, beside: "Work login" },
		},
	}));
	expect(trigger().textContent).toContain(workLabel("medium"));
	expect(trigger().textContent).not.toContain(high);
	expect(composer.getByRole("button", { name: "Work login" })).toBeTruthy();
	expect(composer.getByRole("button", { name: t("work.launch.effortOverride", { effort: high }) })).toBeTruthy();
	expect(screen.getByTestId("running").textContent).toContain("Pine");
	expect(running.pick).not.toHaveBeenCalled();
	mounted.rerender(view(props));
	expect(composer.queryByRole("button", { name: "Work login" })).toBeNull();
	expect(trigger().textContent).toContain(effortLabel("medium"));
});

const nextRoomAtMs = Date.now() + 3_600_000;
const fullLogin = {
	providerId: "east", executionProfile: { kind: "provider_default" as const }, reason: "limit",
	limit: { window: "weekly" as const, resetsAtMs: nextRoomAtMs },
};
const limitedAccount = { accountName: "Home", fullUntilMs: nextRoomAtMs };

it("keeps the kind in the Work row and the reset on the actual account when every login is full", () => {
	const { props, pick } = launch();
	const refusal = { logins: [fullLogin], nextRoomAtMs };
	const mounted = render(<AgentLaunchMenu {...props} workRefusal={refusal} selectedUsage={limitedAccount} />);
	const trigger = screen.getByRole("button");
	expect(trigger.querySelector(".text-status-warn")?.textContent).toBe(t("work.launch.noRoom"));
	expect(trigger.textContent).not.toContain(props.model);
	open(trigger);
	expect(screen.getByRole("menuitem", { name: label("work") }).textContent)
		.toBe(launchFieldLabel("work") + workLabel("medium"));
	const time = momentLabel(nextRoomAtMs, Date.now());
	expect(screen.getByRole("menuitem", { name: label("account") }).textContent)
		.toContain(`Home · ${t("work.launch.accountLimit", { time })}`);
	mounted.rerender(<AgentLaunchMenu {...props} disabled />);
	expect(screen.queryByRole("menu")).toBeNull();
	expect(pick).not.toHaveBeenCalled();
});

it.each([
	{ cause: "a provider without a login", model: "Cedar", refusal: {
		logins: [fullLogin], services: [{ providerId: "west", reason: "unconfirmed" }], nextRoomAtMs,
	} },
	{ cause: "an unconfirmed login", model: "Cedar", refusal: {
		logins: [fullLogin, { providerId: "west", executionProfile: fullLogin.executionProfile, reason: "unconfirmed" }], nextRoomAtMs,
	} },
	{ cause: "no remaining model", model: "", refusal: { logins: [], services: [] } },
])("does not describe $cause as exhausted in the pill, Work row or kinds submenu", ({ model, refusal }) => {
	const { props, pick } = launch();
	const hard = workLabel("hard");
	const reason = t("work.launch.cannotStart");
	render(<AgentLaunchMenu {...props} choice="hard" model={model} workRefusal={refusal}
		selectedUsage={model ? limitedAccount : undefined} rows={{
			...props.rows,
			work: { value: hard, content: <LaunchWorkOptions level="hard" onSelect={pick}
				previews={{ hard: { refusal }, medium: { label: "Maple" }, easy: { label: "Pine" } }} /> },
		}}
	/>);
	const trigger = screen.getByRole("button");
	expect(trigger.textContent).toBe(`${hard}·${reason}`);
	open(trigger);
	const work = screen.getByRole("menuitem", { name: label("work") });
	expect(work.textContent).toBe(launchFieldLabel("work") + hard);
	const value = model ? `${model} · ${t("work.new.providerUnavailable")}` : t("work.launch.noModelAvailable");
	expect(screen.getByRole("menuitem", { name: label("model") }).textContent).toBe(launchFieldLabel("model") + value);
	if (model) {
		const time = momentLabel(nextRoomAtMs, Date.now());
		expect(screen.getByRole("menuitem", { name: label("account") }).textContent)
			.toContain(`Home · ${t("work.launch.accountLimit", { time })}`);
	}
	open(work);
	const selected = screen.getByRole("menuitemradio", { name: hard, checked: true });
	expect(selected.textContent).toContain(reason);
	expect(selected.textContent).not.toContain(t("work.launch.noRoom"));
	expect(pick).not.toHaveBeenCalled();
});

it("uses only the running surface's commands and explains the permission that skips prompts", () => {
	const { props } = launch();
	const pick = vi.fn();
	const standard = t("agents.chat.permissionDefault");
	const skip = t("agents.chat.permissionSkip");
	render(<AgentLaunchMenu surface="running" model="Cedar" rows={{
		...props.rows,
		account: undefined,
		permissions: {
			value: standard,
			content: <LaunchPermissionOptions
				value="default"
				options={[{ value: "default", label: standard }, { value: "skip_permissions", label: skip }]}
				onSelect={pick}
			/>,
		},
	}} />);
	open(screen.getByRole("button"));
	expect(screen.getAllByRole("menuitem")).toHaveLength(3);
	expect(screen.queryByRole("menuitem", { name: label("account") })).toBeNull();
	open(screen.getByRole("menuitem", { name: label("permissions") }));
	const mode = screen.getByRole("menuitemradio", { name: skip, description: t("agents.permission.bypassHint") });
	fireEvent.click(mode);
	expect(pick).toHaveBeenCalledExactlyOnceWith("skip_permissions");
});

it("keeps an unavailable model visible while arrow navigation goes to the next supported option", () => {
	const pick = vi.fn();
	const reason = "Waiting for a newer runtime";
	const groups = [{
		providerId: "north", label: "North",
		models: [{ label: "Cedar", value: "one", unavailableReason: reason }, { label: "Elm", value: "two" }],
	}];
	render(<AgentLaunchMenu surface="new" model="Cedar" rows={{
		model: {
			value: "Cedar",
			content: <LaunchModelList groups={groups} selected={{ providerId: "north", model: "one" }} onSelect={pick} />,
		},
	}} />);
	open(screen.getByRole("button"));
	open(screen.getByRole("menuitem", { name: label("model") }));
	const selected = screen.getByRole("menuitemradio", { checked: true });
	expect(selected.textContent).toContain(reason);
	fireEvent.click(selected);
	expect(pick).not.toHaveBeenCalled();
	fireEvent.keyDown(screen.getByRole("searchbox"), { key: "ArrowDown" });
	expect(document.activeElement).toBe(screen.getByRole("menuitemradio", { name: "Elm" }));
});

it.each([0, 1])("skips only full quota group %i and uses the selected model for the pill and account", (full) => {
	const pick = vi.fn();
	const now = Date.now();
	const fullUntilMs = now + 3600000;
	const groups = ["River", "Wind"].map((quotaGroup, index) => ({
		providerId: "south", label: "South", quotaGroup,
		usage: index === full ? { accountName: "Home", fullUntilMs } : { accountName: "Home", leftPercent: 64 },
		models: [{ label: index ? "Breeze" : "Rain", value: index ? "wind-3" : "river-4" }],
	}));
	render(<AgentLaunchMenu surface="new" model="Rain" selectedUsage={groups[0].usage} rows={{
		account: current("Home"),
		model: {
			value: "Rain",
			content: <LaunchModelList groups={groups} onSelect={(provider, model) => pick(provider, model)} />,
		},
	}} />);
	const trigger = screen.getByRole("button");
	expect(trigger.textContent).toBe(full === 0 ? `Rain·${t("work.launch.noRoom")}` : "Rain");
	if (full === 0) expect(trigger.querySelector(".text-status-warn")?.textContent).toBe(t("work.launch.noRoom"));
	open(trigger);
	const until = t("work.launch.accountLimit", { time: momentLabel(fullUntilMs, now) });
	const left = t("work.launch.left", { percent: 64 });
	expect(screen.getByRole("menuitem", { name: label("account") }).textContent).toContain(full === 0 ? until : left);
	open(screen.getByRole("menuitem", { name: label("model") }));
	const rows = screen.getAllByRole("group");
	expect(rows).toHaveLength(2);
	const options = screen.getAllByRole("menuitemradio");
	expect(options[full].hasAttribute("data-disabled")).toBe(true);
	expect(options[1 - full].hasAttribute("data-disabled")).toBe(false);
	expect(rows[full].textContent).toContain(until);
	expect(rows[1 - full].textContent).toContain(left);
	fireEvent.keyDown(screen.getByRole("searchbox"), { key: "ArrowDown" });
	expect(document.activeElement).toBe(options[1 - full]);
	fireEvent.change(screen.getByRole("searchbox"), { target: { value: "Breeze" } });
	expect(screen.getByRole("group")).toBe(rows[1]);
	fireEvent.click(screen.getByRole("menuitemradio", { name: "Breeze" }));
	if (full === 1) expect(pick).not.toHaveBeenCalled();
	else expect(pick).toHaveBeenCalledExactlyOnceWith("south", "wind-3");
});

it("enables a model on the shared clock tick without guessing a new balance", async () => {
	vi.useFakeTimers();
	try {
		const usage = { accountName: "Home", fullUntilMs: Date.now() + 5000, leftPercent: 0 };
		const groups = [{ providerId: "south", label: "South", usage, models: [{ value: "rain", label: "Rain" }] }];
		const pick = vi.fn();
		render(<AgentLaunchMenu surface="new" model="Rain" selectedUsage={usage} rows={{
			account: current("Home"),
			model: { value: "Rain", content: <LaunchModelList groups={groups} onSelect={pick} /> },
		}} />);
		const trigger = screen.getByRole("button");
		open(trigger);
		open(screen.getByRole("menuitem", { name: label("model") }));
		const rain = screen.getByRole("menuitemradio");
		expect(rain.hasAttribute("data-disabled")).toBe(true);
		await act(async () => { await vi.advanceTimersByTimeAsync(31000); });
		expect(rain.hasAttribute("data-disabled")).toBe(false);
		expect(trigger.textContent).toContain("Rain");
		expect(screen.getByRole("group").textContent).toBe("SouthHomeRain");
		fireEvent.keyDown(rain, { key: "ArrowLeft" });
		expect(screen.getByRole("menuitem", { name: label("account") }).textContent).toBe(`${launchFieldLabel("account")}Home`);
	} finally {
		vi.useRealTimers();
	}
});
