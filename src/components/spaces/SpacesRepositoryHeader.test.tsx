// @vitest-environment jsdom
import { useState } from "react";
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { Project } from "@/types";
import { SpacesRepositoryHeader } from "./SpacesRepositoryHeader";

afterEach(cleanup);
const PROJECT: Project = {
	id: "p1",
	name: "Dure",
	path: "/repo",
	kind: "local",
	isRepo: true,
};
describe("SpacesRepositoryHeader disclosure", () => {
	it("folds and reopens the queue from its chevron and name", () => {
		function Repository() {
			const [collapsed, setCollapsed] = useState(false);
			return (
				<section aria-labelledby="repo-heading">
					<SpacesRepositoryHeader
						group={{ key: "p1", label: "Dure", projectId: "p1", spaces: [] }}
						headingId="repo-heading"
						collapsed={collapsed}
						onToggleCollapsed={() => setCollapsed((value) => !value)}
						projects={[PROJECT]}
						sshHosts={[]}
					/>
				</section>
			);
		}
		const { container } = render(<Repository />);
		const toggle = screen.getByRole("button", { name: "Dure" });
		// Click the decorative path itself, just as the pointer hits the glyph.
		fireEvent.click(container.querySelector(".lucide-chevron-right path")!);
		expect(toggle.getAttribute("aria-expanded")).toBe("false");
		expect(screen.getByRole("heading", { name: "Dure" })).toBeTruthy();
		expect(screen.getByRole("region", { name: "Dure" })).toBeTruthy();
		fireEvent.click(screen.getByText("Dure"));
		expect(toggle.getAttribute("aria-expanded")).toBe("true");
		fireEvent.click(screen.getByText("Dure"));
		expect(toggle.getAttribute("aria-expanded")).toBe("false");
	});
});
