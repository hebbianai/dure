// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { ProjectRepositoryNotice } from "./ProjectRepositoryNotice";

afterEach(cleanup);

it("says that Windows blocks Git, and can look again", () => {
	render(<ProjectRepositoryNotice state={{ status: "blocked" }} recheck={vi.fn()} />);
	expect(screen.getByRole("status").textContent).toBe(t("panels.git.availability.blocked"));
	expect(screen.getByRole("button", { name: t("panels.git.availability.recheck") })).toBeTruthy();
});
