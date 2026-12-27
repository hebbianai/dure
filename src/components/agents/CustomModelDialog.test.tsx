// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CustomModelDialog } from "@/components/agents/CustomModelDialog";
import { t } from "@/lib/i18n";

afterEach(cleanup);

describe("CustomModelDialog", () => {
	it("validates model IDs, trims valid input, and restores Auto when cleared", () => {
		const onSave = vi.fn();
		const onOpenChange = vi.fn();
		const { rerender } = render(
			<CustomModelDialog
				open
				value="grok-3"
				onOpenChange={onOpenChange}
				onSave={onSave}
			/>,
		);

		const input = screen.getByLabelText(
			t("agents.chat.modelLabel"),
		) as HTMLInputElement;
		expect(input.value).toBe("grok-3");

		fireEvent.change(input, { target: { value: "bad model!" } });
		fireEvent.keyDown(input, { key: "Enter" });
		expect(
			screen.getByText(t("agents.catalog.customModelInvalid")),
		).toBeTruthy();
		expect(onSave).not.toHaveBeenCalled();
		expect(onOpenChange).not.toHaveBeenCalled();

		fireEvent.change(input, { target: { value: "  grok-4.5  " } });
		expect(
			screen.queryByText(t("agents.catalog.customModelInvalid")),
		).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("common.save") }));
		expect(onSave).toHaveBeenCalledWith("grok-4.5");
		expect(onOpenChange).toHaveBeenCalledWith(false);

		rerender(
			<CustomModelDialog
				open={false}
				value="grok-4.5"
				onOpenChange={onOpenChange}
				onSave={onSave}
			/>,
		);
		rerender(
			<CustomModelDialog
				open
				value="grok-4.5"
				onOpenChange={onOpenChange}
				onSave={onSave}
			/>,
		);
		const reopened = screen.getByLabelText(t("agents.chat.modelLabel"));
		fireEvent.change(reopened, { target: { value: "   " } });
		fireEvent.click(screen.getByRole("button", { name: t("common.save") }));
		expect(onSave).toHaveBeenLastCalledWith(null);
	});
});
