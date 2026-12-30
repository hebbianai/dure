// @vitest-environment jsdom

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Sidebar } from "@/components/sidebar/Sidebar";
import { t } from "@/lib/i18n";
import { RAIL_VIEWS } from "@/lib/sidebar/railViews";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useStore } from "@/store";

vi.mock("@/components/spaces/SpacesPane", () => ({
	SpacesPane: () => <section aria-label="Spaces content" />,
}));

vi.mock("@/components/automations/AutomationsPane", () => ({
	AutomationsPane: () => <section aria-label="Automations content" />,
}));

beforeEach(() => {
	useWindowSidebarStore.setState({ open: true, tab: "automations" });
	useStore.setState((state) => ({
		uiPrefs: {
			...state.uiPrefs,
			railViews: Object.fromEntries(
				RAIL_VIEWS.map((view) => [view.id, "shown"]),
			),
		},
	}));
});

afterEach(() => {
	cleanup();
	vi.unstubAllEnvs();
	useWindowSidebarStore.setState({ open: true, tab: "spaces" });
});

it("shows the saved Automations selection on both the rail and panel", async () => {
	render(<Sidebar />);
	expect(
		await screen.findByRole("region", { name: "Automations content" }),
	).toBeTruthy();
	expect(screen.queryByRole("region", { name: "Spaces content" })).toBeNull();
	expect(useWindowSidebarStore.getState().tab).toBe("automations");
	expect(
		screen
			.getByRole("button", { name: t("automations.title") })
			.getAttribute("aria-pressed"),
	).toBe("true");
});

it("shows Automations in production", async () => {
	vi.stubEnv("PROD", true);
	render(<Sidebar />);

	expect(
		await screen.findByRole("region", { name: "Automations content" }),
	).toBeTruthy();
	expect(
		screen.getByRole("button", { name: t("automations.title") }),
	).toBeTruthy();
});
