// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { dailyReviewWorkflow } from "@/lib/automations/graphEditing";
import { t } from "@/lib/i18n";
import { chooseSelectValue, openSelect } from "@/test/select";
import { GraphInputField } from "./GraphInputField";

afterEach(cleanup);

function permissions() {
	const { definition } = dailyReviewWorkflow(
		{ name: "Review", collect: "Changes", review: "Review", prompt: "Review" }, "UTC", "project",
	);
	const node = definition.nodes[1];
	const onChange = vi.fn();
	const field = () => (
		<GraphInputField field="permissionMode" spec={{ valueType: "string", required: false, acceptsOutput: false }}
			node={node} definition={definition} catalog={[]} projects={[]} onChange={onChange} onSelect={vi.fn()} />
	);
	return { node, field, onChange };
}

it("shows a stored unsupported graph bypass until another mode is chosen", () => {
	const { node, field, onChange } = permissions();
	node.inputs.providerId = { kind: "literal", value: "goose" };
	node.inputs.permissionMode = { kind: "literal", value: "skip_permissions" };
	const { rerender } = render(field());
	const mode = screen.getByRole("combobox");
	expect(mode.textContent).toContain(t("automations.skipPermissions"));
	chooseSelectValue(mode, "default");
	expect(onChange).toHaveBeenCalledWith({ kind: "literal", value: "default" });
	node.inputs.permissionMode = onChange.mock.calls[0][0];
	rerender(field());
	openSelect(mode);
	expect(screen.queryByRole("option", { name: t("automations.skipPermissions") })).toBeNull();
});

it("offers both choices when another step supplies the provider", () => {
	const { node, field } = permissions();
	node.inputs.providerId = { kind: "output", nodeId: "collect", field: "stdout" };
	render(field());
	openSelect(screen.getByRole("combobox"));
	expect(screen.getByRole("option", { name: t("automations.defaultPermissions") })).toBeTruthy();
	expect(screen.getByRole("option", { name: t("automations.skipPermissions") })).toBeTruthy();
});
