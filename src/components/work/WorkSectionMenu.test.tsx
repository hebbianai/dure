// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { WorkSectionDialog } from "@/components/work/WorkSectionMenu";
import { t } from "@/lib/i18n";

afterEach(cleanup);

it("moves once on Enter after composition, and never creates a blank section", () => {
	const move = vi.fn();
	const close = vi.fn();
	render(<WorkSectionDialog move={move} close={close} />);
	const input = screen.getByRole("textbox", { name: t("work.row.sectionName") });
	fireEvent.change(input, { target: { value: "   " } });
	fireEvent.keyDown(input, { key: "Enter" });
	expect(screen.getByRole("button", { name: t("work.row.move") }).hasAttribute("disabled")).toBe(true);
	fireEvent.change(input, { target: { value: "  출시  " } });
	fireEvent.keyDown(input, { key: "Enter", isComposing: true });
	expect(move).not.toHaveBeenCalled();
	expect(close).not.toHaveBeenCalled();
	fireEvent.keyDown(input, { key: "Enter" });
	expect(move).toHaveBeenCalledExactlyOnceWith("출시");
	expect(close).toHaveBeenCalledTimes(1);
});
