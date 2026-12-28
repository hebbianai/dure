// @vitest-environment jsdom

import { cleanup, fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { BackendNoticeChips } from "./BackendNoticeChips";

vi.mock("@/lib/i18n", () => ({
	currentLang: () => "en",
	t: (message: string) => message,
}));
vi.mock("@/lib/settings/settingsBus", () => ({
	openSettingsPage: vi.fn(),
}));

afterEach(() => {
	cleanup();
	useBackendCompatibilityStore.setState({
		compatibility: null,
		backends: [],
	});
});

describe("BackendNoticeChips", () => {
	it("draws nothing while every backend matches", () => {
		const { container } = render(<BackendNoticeChips />);
		expect(container.childElementCount).toBe(0);
	});

	it("opens Settings → Servers from an outdated backend's chip", () => {
		useBackendCompatibilityStore.setState({
			backends: [
				{
					profileId: "build-vm",
					remote: { host: "build.example.test", port: 22, user: "dure" },
					kind: "outdated",
					reason: "features",
					version: "0.2.63",
				},
			],
		});

		const chip = render(<BackendNoticeChips />).getByRole("button", {
			name: "workspace.backendRelease.lacksFeatures workspace.backendRelease.action",
		});
		expect(chip.textContent).toBe("workspace.backendSkew.outdated");
		fireEvent.click(chip);

		expect(openSettingsPage).toHaveBeenCalledWith("backends");
	});
});
