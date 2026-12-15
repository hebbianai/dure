// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { BackendNoticeChips } from "./BackendNoticeChips";
import { testProfileEvidence } from "@/test/dureBackendRouteFixtures";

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
	it("explains the bounded Windows preview instead of suggesting a restart", () => {
		useBackendCompatibilityStore.setState({
			compatibility: {
				mode: "degraded",
				comparisonBasis: "none",
				frontendBuildId: "0.1.4+frontend",
				frontendSourceRevision: null,
				frontendWorktreeOverlay: "unknown",
				frontendRuntimeFingerprint: null,
				backend: {
					name: "dure-backend-windows-preview",
					packageVersion: "0.1.4",
					protocolVersion: 1,
					buildId: "0.1.4+backend",
					runtimeFingerprint: null,
					features: ["windows.desktop-preview-v1"],
				},
				missingFeatures: ["hmux.managed-create-advance-v1"],
			},
		});

		const chip = render(<BackendNoticeChips />).getByText(
			"workspace.windowsPreview.label",
		);

		expect(chip.getAttribute("aria-label")).toBe("workspace.windowsPreview.detail");
		expect(screen.queryByText("workspace.backendSkew.incompatible")).toBeNull();
	});

	it("draws nothing while every backend matches", () => {
		const { container } = render(<BackendNoticeChips />);
		expect(container.childElementCount).toBe(0);
	});

	it("opens Settings → Backends from an outdated backend's chip", () => {
		useBackendCompatibilityStore.setState({
			backends: [
				{
					profileId: "build-vm",
					profile: testProfileEvidence("build-vm"),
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
