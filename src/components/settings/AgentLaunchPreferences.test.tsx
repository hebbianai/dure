// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, onTestFinished as afterTest, vi } from "vitest";
import { AgentLaunchPreferences, DefaultProvider } from "@/components/settings/AgentLaunchPreferences";
import { currentLang, setLang, t } from "@/lib/i18n";
import { synchronizeProviderLaunchDefaults } from "@/lib/settings/providerLaunchDefaults";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const mocks = vi.hoisted(() => ({ update: vi.fn(), invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@/lib/settings/providerLaunchDefaults", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/settings/providerLaunchDefaults")
	>()),
	updateProviderLaunchPermissionDefault: mocks.update,
}));
const document = {
	schemaVersion: 1 as const,
	revision: 1,
	defaults: {},
	fingerprint: `sha256:${"a".repeat(64)}`,
};
const label = () =>
	t("settings.general.providerSkipPermissions", { label: "Claude Code" });

afterEach(() => {
	cleanup();
	mocks.update.mockReset();
	mocks.invoke.mockReset();
	useStore.setState({
		skipPermissions: {},
		providerLaunchDefaults: null,
		providerLaunchDefaultsBackend: null,
		providerLaunchDefaultsProfileId: null,
		providerLaunchDefaultsError: null,
		legacySkipPermissions: undefined,
	});
});

describe("AgentLaunchPreferences", () => {
	it("recovers a failed initial load in place using the confirmed backend defaults", async () => {
		mocks.invoke.mockRejectedValueOnce({
			code: "provider_launch_defaults_unavailable",
		});
		await expect(synchronizeProviderLaunchDefaults()).rejects.toMatchObject({
			code: "provider_launch_defaults_unavailable",
		});
		mocks.invoke.mockClear();
		let finish = (_value: unknown) => {};
		mocks.invoke.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					finish = resolve;
				}),
		);
		render(<AgentLaunchPreferences />);
		const control = screen.getByRole("switch", {
			name: label(),
		}) as HTMLButtonElement;
		expect(control.disabled).toBe(true);
		expect(screen.getByRole("alert").textContent).toContain(
			t("settings.general.providerDefaults.failed"),
		);
		const retry = screen.getByRole("button", {
			name: t("common.retry"),
		}) as HTMLButtonElement;
		fireEvent.click(retry);
		expect(retry.disabled).toBe(true);
		expect(control.disabled).toBe(true);
		expect(control.getAttribute("aria-checked")).toBe("false");
		fireEvent.click(retry);
		expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith(
			"dure_backend_request",
			{
				route: { kind: "selected", profileId: "local" },
				operation: "provider_launch_defaults.get",
				body: { schemaVersion: 2 },
			},
		);
		await act(async () => {
			finish({
				schemaVersion: 1,
				backendId: "local",
				backendGeneration: "generation-1",
				routeAuthority: testDureBackendRouteAuthority(
					"local",
					"generation-1",
					"local",
				),
				result: {
					schemaVersion: 1,
					document: {
						...document,
						defaults: { claude: { permissionMode: "bypass_approvals" } },
					},
				},
			});
		});
		await waitFor(() => expect(control.disabled).toBe(false));
		expect(control.getAttribute("aria-checked")).toBe("true");
		expect(screen.queryByRole("alert")).toBeNull();
		expect(
			screen.queryByRole("button", { name: t("common.retry") }),
		).toBeNull();
		expect(mocks.update).not.toHaveBeenCalled();
		expect(mocks.invoke).toHaveBeenCalledTimes(1);
	});

	it("retains confirmed permissions and allows another retry if the reload fails", async () => {
		useStore.setState({
			providerLaunchDefaults: document,
			skipPermissions: { claude: true },
			providerLaunchDefaultsError: "provider_launch_defaults_unavailable",
		});
		mocks.invoke.mockRejectedValue({
			code: "provider_launch_defaults_unavailable",
		});
		render(<AgentLaunchPreferences />);
		const retry = screen.getByRole("button", {
			name: t("common.retry"),
		}) as HTMLButtonElement;
		const control = screen.getByRole("switch", {
			name: label(),
		}) as HTMLButtonElement;
		fireEvent.click(retry);
		expect(control.disabled).toBe(true);
		await waitFor(() => expect(retry.disabled).toBe(false));
		expect(control.disabled).toBe(false);
		expect(control.getAttribute("aria-checked")).toBe("true");
		expect(screen.getByRole("alert").textContent).toContain(
			t("settings.general.providerDefaults.failed"),
		);
		fireEvent.click(retry);
		await waitFor(() => expect(retry.disabled).toBe(false));
		expect(mocks.invoke).toHaveBeenCalledTimes(2);
		expect(mocks.update).not.toHaveBeenCalled();
	});

	it("waits for the backend permission default and retains the saved choice on remount", async () => {
		useStore.setState({
			skipPermissions: {},
			providerLaunchDefaults: document,
		});
		let finish = () => {};
		mocks.update.mockImplementationOnce(
			() =>
				new Promise<void>((resolve) => {
					finish = resolve;
				}),
		);
		const view = render(<AgentLaunchPreferences />);
		const control = screen.getByRole("switch", { name: label() });
		fireEvent.click(control);
		expect(mocks.update).not.toHaveBeenCalled();
		fireEvent.click(screen.getByRole("button", { name: t("agents.permission.bypassConfirm") }));
		expect(mocks.update).toHaveBeenCalledExactlyOnceWith("claude", true);
		expect((control as HTMLButtonElement).disabled).toBe(true);
		expect(control.getAttribute("aria-checked")).toBe("false");
		await act(async () => {
			useStore.setState({
				skipPermissions: { claude: true },
				providerLaunchDefaults: {
					...document,
					revision: 2,
					defaults: { claude: { permissionMode: "bypass_approvals" } },
				},
			});
			finish();
		});
		await waitFor(() =>
			expect((control as HTMLButtonElement).disabled).toBe(false),
		);
		view.unmount();
		render(<AgentLaunchPreferences />);
		expect(
			screen
				.getByRole("switch", { name: label() })
				.getAttribute("aria-checked"),
		).toBe("true");
	});

	it("keeps the previous permission value and shows the backend error when saving fails", async () => {
		useStore.setState({
			skipPermissions: { claude: true },
			providerLaunchDefaults: document,
		});
		mocks.update.mockImplementationOnce(async () => {
			useStore.setState({
				providerLaunchDefaultsError: "provider_launch_defaults_unavailable",
			});
			throw new Error("unavailable");
		});
		render(<AgentLaunchPreferences />);
		const control = screen.getByRole("switch", { name: label() });
		fireEvent.click(control);
		await waitFor(() =>
			expect((control as HTMLButtonElement).disabled).toBe(false),
		);
		expect(mocks.update).toHaveBeenCalledExactlyOnceWith("claude", false);
		expect(control.getAttribute("aria-checked")).toBe("true");
		expect(screen.getByRole("alert").textContent).toContain(
			t("settings.general.providerDefaults.failed"),
		);
	});
});

it("confirms the shared bypass and leaves mixed provider choices untouched on cancellation", () => {
	useStore.setState({ providerLaunchDefaults: document, skipPermissions: { claude: true } });
	render(<AgentLaunchPreferences />);
	expect(mocks.update).not.toHaveBeenCalled();
	fireEvent.click(screen.getByRole("radio", {name: t("agents.chat.permissionSkip")}));
	expect(screen.getByRole("alertdialog").textContent).toContain(t("agents.permission.bypassHint"));
	fireEvent.click(screen.getByRole("button", {name: t("common.cancel")}));
	expect(screen.queryByRole("alertdialog")).toBeNull();
	expect(mocks.update).not.toHaveBeenCalled();
	expect(useStore.getState().skipPermissions).toEqual({claude:true});
});

it("applies one confirmed choice to all offered providers with a permission switch", async () => {
	useStore.setState({providerLaunchDefaults:document,skipPermissions:{}});
	mocks.update.mockResolvedValue(undefined);
	render(<AgentLaunchPreferences />);
	const bypass = screen.getByRole("radio",{name:t("agents.chat.permissionSkip")});
	fireEvent.keyDown(screen.getByRole("radio",{name:t("agents.chat.permissionDefault")}), {key:"ArrowRight"});
	expect(bypass.getAttribute("aria-checked")).toBe("false");
	expect(mocks.update).not.toHaveBeenCalled();
	fireEvent.click(screen.getByRole("button",{name:t("agents.permission.bypassConfirm")}));
	expect(mocks.update).toHaveBeenCalledExactlyOnceWith(expect.arrayContaining(["codex","claude"]),true);
	expect(bypass.hasAttribute("disabled")).toBe(true);
	await waitFor(() => expect(bypass.hasAttribute("disabled")).toBe(false));
});

it("turns off saved bypasses for hidden or uninstalled providers too", async () => {
	useStore.setState({ installedAgents: [], providerLaunchDefaults: document, skipPermissions: { gemini: true } });
	mocks.update.mockResolvedValue(undefined);
	render(<AgentLaunchPreferences />);
	const rules = screen.getByRole("radio", { name: t("agents.chat.permissionDefault") });
	expect(rules.getAttribute("aria-checked")).toBe("false");
	fireEvent.click(rules);
	expect(mocks.update).toHaveBeenCalledExactlyOnceWith(expect.arrayContaining(["gemini", "claude", "codex"]), false);
	await waitFor(() => expect(rules.hasAttribute("disabled")).toBe(false));
});

it("shows the saved permission as the raised pill and keeps it selected until confirmation", ({ onTestFinished }) => {
	const lang = currentLang();
	onTestFinished(() => setLang(lang));
	setLang("en");
	useStore.setState({ providerLaunchDefaults: document, skipPermissions: {} });
	render(<AgentLaunchPreferences />);
	const rules = screen.getByRole("radio", { name: t("agents.chat.permissionDefault") });
	const bypass = screen.getByRole("radio", { name: t("agents.chat.permissionSkip") });
	fireEvent.click(bypass);
	expect(rules.getAttribute("aria-checked")).toBe("true");
	expect(rules.classList.contains("dark:bg-glass-tray")).toBe(true);
	expect(bypass.classList.contains("dark:bg-glass-tray")).toBe(false);
	expect(bypass.tabIndex).toBe(-1);
	expect(screen.getByRole("button", { name: "Let agents run without asking" })).toBeTruthy();
});

it.each([true, false, null])("reflects this computer’s approval support (%s) until bypassed", (commandApproval) => {
	const { installedAgents, uiPrefs, applyProviderLaunchDefaultsProjection } = useStore.getState();
	afterTest(() => { useStore.setState({ installedAgents, uiPrefs }); });
	useStore.setState({ installedAgents: ["cline", "oh-my-pi"], uiPrefs: { ...uiPrefs, interfaceMode: "pro" } });
	applyProviderLaunchDefaultsProjection({
		document: { ...document, defaults: {} },
		backend: { id: "local", generation: "generation-1", commandApproval: commandApproval ?? false },
		readerVersion: 1,
	}, "local");
	if (commandApproval === null) useStore.setState({ providerLaunchDefaultsBackend: null });
	else useStore.setState({ providerLaunchDefaultsError: "provider_launch_defaults_unavailable" });
	render(<AgentLaunchPreferences />);
	const cline = t(commandApproval ? "agents.permission.asks" : "agents.permission.withoutAsking", { agent: "Cline" });
	const omp = t(commandApproval ? "agents.permission.terminalOnly" : "agents.permission.withoutAsking", { agent: "Oh My Pi" });
	// A failed re-read keeps the last answer. Without one, nothing is claimed.
	expect(Boolean(screen.queryByText(cline))).toBe(commandApproval !== null);
	expect(Boolean(screen.queryByText(omp))).toBe(commandApproval !== null);
	expect(Boolean(screen.queryByText(t("agents.permission.asks", { agent: "Cline" })))).toBe(commandApproval === true);
	act(() => { useStore.setState({ skipPermissions: { cline: true, "oh-my-pi": true } }); });
	expect(screen.queryByText(cline)).toBeNull();
	expect(screen.queryByText(omp)).toBeNull();
});

it("shows the Cline bypass saved before the switch was available", ({ onTestFinished }) => {
	const { installedAgents, uiPrefs, applyProviderLaunchDefaultsProjection } = useStore.getState();
	onTestFinished(() => { useStore.setState({ installedAgents, uiPrefs }); });
	useStore.setState({ installedAgents: ["cline"], uiPrefs: { ...uiPrefs, interfaceMode: "pro" } });
	applyProviderLaunchDefaultsProjection({
		document: { ...document, defaults: { cline: { permissionMode: "bypass_approvals" } } },
		backend: { id: "local", generation: "generation-1" },
		readerVersion: 1,
	}, "local");
	render(<AgentLaunchPreferences />);
	const name = t("settings.general.providerSkipPermissions", { label: "Cline" });
	expect(screen.getByRole("switch", { name }).getAttribute("aria-checked")).toBe("true");
});

it("explains provider rules on the OpenCode row and omits the Droid bypass", ({ onTestFinished }) => {
	const lang = currentLang();
	const { installedAgents, uiPrefs } = useStore.getState();
	onTestFinished(() => {
		setLang(lang);
		useStore.setState({ installedAgents, uiPrefs });
	});
	setLang("en");
	useStore.setState({
		installedAgents: ["opencode", "droid", "goose"],
		skipPermissions: {},
		uiPrefs: { ...uiPrefs, interfaceMode: "pro" },
		providerLaunchDefaults: document,
	});
	render(<AgentLaunchPreferences />);
	const switchFor = (label: string) => screen.queryByRole("switch", {
		name: t("settings.general.providerSkipPermissions", { label }),
	});
	expect(switchFor("Goose")).toBeNull();
	expect(screen.getByText("Goose runs commands without asking, unless you changed that in Goose.")).toBeTruthy();
	expect(switchFor("Droid")).toBeNull();
	expect(switchFor("OpenCode")).toBeTruthy();
	const notice = "OpenCode runs commands without asking, unless you changed that in OpenCode.";
	expect(screen.getByText(notice)).toBeTruthy();
	act(() => useStore.setState({ skipPermissions: { opencode: true } }));
	expect(switchFor("OpenCode")?.getAttribute("aria-checked")).toBe("true");
	expect(screen.queryByText(notice)).toBeNull();
});

it("explains a moved default only in Settings until dismissal or a manual choice", () => {
	const { uiPrefs, defaultProviderUpgrade } = useStore.getState();
	const message = t("settings.general.defaultProvider.moved", { label: "Claude Code" });
	try {
		useStore.setState({ defaultProviderUpgrade: "moved", uiPrefs: { ...uiPrefs, defaultProvider: "claude" } });
		const view = render(<AgentLaunchPreferences />);
		expect(screen.queryByText(message)).toBeNull();
		view.rerender(<DefaultProvider showUpgrade />);
		expect(screen.getByText(message)).toBeTruthy();
		expect(screen.queryByText(t("settings.general.defaultProvider.desc"))).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("common.close") }));
		expect(screen.queryByText(message)).toBeNull();
		expect(useStore.getState().uiPrefs.defaultProvider).toBe("claude");
		act(() => useStore.setState({ defaultProviderUpgrade: "moved" }));
		fireEvent.click(screen.getByRole("radio", { name: t("settings.general.defaultProvider.auto") }));
		expect(useStore.getState().uiPrefs.defaultProvider).toBeUndefined();
		expect(screen.getByText(t("settings.general.defaultProvider.desc"))).toBeTruthy();
		expect(useStore.getState().defaultProviderUpgrade).toBeUndefined();
	} finally {
		act(() => useStore.setState({ uiPrefs, defaultProviderUpgrade }));
	}
});
