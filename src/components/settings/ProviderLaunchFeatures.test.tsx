// @vitest-environment jsdom
import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ProviderLaunchFeatures } from "@/components/settings/ProviderLaunchFeatures";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";

const mocks = vi.hoisted(() => ({ update: vi.fn() }));
vi.mock("@/lib/settings/providerLaunchDefaults", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/settings/providerLaunchDefaults")
	>()),
	updateProviderLaunchFeature: mocks.update,
}));

const backend = { id: "local", generation: "generation-1" };
const fingerprint = `sha256:${"a".repeat(64)}`;
const title = () =>
	t("settings.general.launchFeature.experimental_code_mode.title");

afterEach(() => {
	cleanup();
	mocks.update.mockReset();
	useStore.setState({
		providerLaunchDefaults: null,
		providerLaunchDefaultsBackend: null,
		providerLaunchDefaultsProfileId: null,
		providerLaunchDefaultsReaderVersion: null,
	});
});

describe("ProviderLaunchFeatures", () => {
	it("turns Claude Code's Code Mode on through the backend's launch defaults", async () => {
		let finish = () => {};
		mocks.update.mockReturnValue(
			new Promise<void>((resolve) => {
				finish = resolve;
			}),
		);
		useStore.getState().applyProviderLaunchDefaultsProjection(
			{
				document: {
					schemaVersion: 1,
					revision: 1,
					defaults: { claude: { permissionMode: "require_approvals" } },
					fingerprint,
				},
				backend,
				readerVersion: 2,
			},
			"local",
		);
		render(<ProviderLaunchFeatures />);
		const control = screen.getByRole("switch", {
			name: title(),
		}) as HTMLButtonElement;
		expect(control.getAttribute("aria-checked")).toBe("false");
		expect(
			screen.getByText(
				t("settings.general.launchFeature.experimental_code_mode.desc"),
			),
		).toBeTruthy();

		fireEvent.click(control);
		expect(mocks.update).toHaveBeenCalledExactlyOnceWith(
			"claude",
			"experimental_code_mode",
			true,
		);
		expect(control.disabled).toBe(true);
		useStore.getState().applyProviderLaunchDefaultsProjection(
			{
				document: {
					schemaVersion: 2,
					revision: 2,
					defaults: {
						claude: {
							permissionMode: "require_approvals",
							features: ["experimental_code_mode"],
						},
					},
					fingerprint,
				},
				backend,
				readerVersion: 2,
			},
			"local",
		);
		finish();
		await waitFor(() => expect(control.disabled).toBe(false));
		expect(control.getAttribute("aria-checked")).toBe("true");
	});

	it("shows nothing until the backend answers in a version that stores features", () => {
		useStore.getState().applyProviderLaunchDefaultsProjection(
			{
				document: { schemaVersion: 1, revision: 1, defaults: {}, fingerprint },
				backend,
				readerVersion: 1,
			},
			"local",
		);
		render(<ProviderLaunchFeatures />);
		expect(screen.queryByRole("switch")).toBeNull();
	});
});
