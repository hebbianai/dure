// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SpacesRepositoryAddMenu } from "@/components/spaces/SpacesRepositoryAddMenu";
import { t } from "@/lib/i18n";
import type { RepositoryQuickAddTarget } from "@/lib/spaces/repositoryQuickAdd";

afterEach(() => {
	cleanup();
});

const HERE: RepositoryQuickAddTarget = { label: "Dure", path: "/repo" };
const THERE: RepositoryQuickAddTarget = {
	label: "Dure",
	path: "/srv/dure",
	hostId: "h1",
};

function openMenu(targets: readonly RepositoryQuickAddTarget[]) {
	render(
		<SpacesRepositoryAddMenu
			targets={targets}
			sshHosts={[
				{
					id: "h1",
					name: "Build server",
					host: "build.example.com",
					port: 22,
					user: "dev",
					auth: "auto",
				},
			]}
			providers={["claude"]}
			busy={false}
			onAddTerminal={vi.fn()}
			onStartAgent={vi.fn()}
			onAddAgentWithOptions={vi.fn()}
		/>,
	);
	fireEvent.keyDown(
		screen.getByRole("button", {
			name: t("spaces.repository.addTo", { name: "Dure" }),
		}),
		{ key: "Enter" },
	);
}

const widths = (menu: HTMLElement) =>
	menu.className.split(/\s+/).filter((name) => /^(min-|max-)?w-/.test(name));
// A fixed width cut the labels that are longer in other languages.
const FITS_ITS_ITEMS = ["w-max", "min-w-56", "max-w-[calc(100vw-1rem)]"];

describe("SpacesRepositoryAddMenu", () => {
	it("is as wide as its widest item", async () => {
		openMenu([HERE]);
		expect(widths(await screen.findByRole("menu"))).toEqual(FITS_ITS_ITEMS);
	});

	it("is as wide as its widest item where it first asks which computer", async () => {
		openMenu([HERE, THERE]);
		const first = await screen.findByRole("menu");
		expect(widths(first)).toEqual(FITS_ITS_ITEMS);

		fireEvent.keyDown(
			await screen.findByRole("menuitem", { name: /Build server/ }),
			{ key: "ArrowRight" },
		);
		// The inner menu is the one that holds what can be started there.
		const inner = (
			await screen.findByRole("menuitem", { name: /Claude/ })
		).closest<HTMLElement>('[role="menu"]');
		if (!inner || inner === first) throw new Error("the inner menu did not open");
		expect(widths(inner)).toEqual(FITS_ITS_ITEMS);
	});
});
