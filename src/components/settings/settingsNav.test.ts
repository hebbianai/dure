import { describe, expect, it } from "vitest";
import {
	absentSettingsPages,
	basicFoldedSettingsPages,
	settingsNavigationGroups,
} from "@/components/settings/settingsNav";
import { t } from "@/lib/i18n";
import { filterSettingsNavigation } from "@/lib/settings/settingsNavigation";

describe("settings navigation basic-mode folding", () => {
	it("basic keeps setup, phone pairing and environment cleanup pages while folding advanced pages", () => {
		const folded = basicFoldedSettingsPages();
		const ids = settingsNavigationGroups(true, folded).flatMap((group) =>
			group.items.map((item) => item.id),
		);
		expect(ids).toEqual([
			"accounts",
			"providers",
			"agentTooling",
			"general",
			"mobile",
			"workspaces",
			"environments",
			"backends",
			"appearance",
			"notifications",
			"usage",
			"privacy",
		]);
	});

	it("basic finds Mobile by search, where every route to pairing a phone points", () => {
		const basic = settingsNavigationGroups(true, basicFoldedSettingsPages());
		const found = filterSettingsNavigation(
			basic,
			t("settings.mobilePairing.title"),
		).flatMap((group) => group.items.map((item) => item.id));
		expect(found).toContain("mobile");
	});

	it("pro shows every page including the mac group", () => {
		const ids = settingsNavigationGroups(true).flatMap((group) =>
			group.items.map((item) => item.id),
		);
		expect(ids).toContain("providers");
		expect(ids).toContain("macos");
		expect(ids).toContain("mobile");
	});
});

describe("settings pages whose subject is absent", () => {
	it("folds Workspaces without the team's source and Backends without an SSH backend", () => {
		expect([
			...absentSettingsPages({ teamMounted: true, sshBackends: true }),
		]).toEqual([]);
		expect([
			...absentSettingsPages({ teamMounted: false, sshBackends: false }),
		]).toEqual(["workspaces", "backends"]);
		const ids = settingsNavigationGroups(
			true,
			absentSettingsPages({ teamMounted: true, sshBackends: false }),
		).flatMap((group) => group.items.map((item) => item.id));
		expect(ids).toContain("workspaces");
		expect(ids).not.toContain("backends");
	});
});
