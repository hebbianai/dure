import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { workspaceLabel } from "@/lib/team/workspaceLabel";

describe("workspaceLabel", () => {
	it("calls the person's own workspace that, and another by its name", () => {
		expect(workspaceLabel({ id: "org-1", name: "Mina", personal: true })).toBe(
			t("team.workspace.personal"),
		);
		expect(
			workspaceLabel({ id: "org-2", name: "Studio", personal: false }),
		).toBe("Studio");
	});

	it("names a workspace by its id until the host's hello names it", () => {
		expect(workspaceLabel({ id: "org-3" })).toBe("org-3");
	});
});
