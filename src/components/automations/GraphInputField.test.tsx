// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { dailyReviewWorkflow } from "@/lib/automations/graphEditing";
import { t } from "@/lib/i18n";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { chooseSelectValue, openSelect } from "@/test/select";
import { GraphInputField } from "./GraphInputField";

afterEach(cleanup);

function permissions() {
	const { definition } = dailyReviewWorkflow(
		{ name: "Review", collect: "Changes", review: "Review", prompt: "Review" }, "UTC", "project",
	);
	const node = definition.nodes[1];
	const onChange = vi.fn();
	const field = (commandApproval: boolean | null = true, inheritsBypass = false) => (
		<GraphInputField profileId="local" commandApproval={commandApproval} inheritsBypass={inheritsBypass} field="permissionMode" spec={{ valueType: "string", required: false, acceptsOutput: false }}
			node={node} definition={definition} catalog={[]} projects={[]} onChange={onChange} onSelect={vi.fn()} />
	);
	return { node, field, onChange };
}

it.each(["local", "server"])("uses the launch platform for graph choices on %s", (profileId) => {
	setDesktopPlatform("windows");
	const { definition } = dailyReviewWorkflow(
		{ name: "Review", collect: "Changes", review: "Review", prompt: "Review" }, "UTC", "project",
	);
	render(<GraphInputField profileId={profileId} commandApproval inheritsBypass={false} field="providerId"
		spec={{ valueType: "string", required: true, acceptsOutput: false }}
		node={definition.nodes[1]} definition={definition} catalog={[]} projects={[]} onChange={vi.fn()} onSelect={vi.fn()} />);
	openSelect(screen.getByRole("combobox"));
	expect(!!screen.queryByRole("option", { name: "Antigravity" })).toBe(profileId === "server");
});

it("shows only the selected computer's active approval hint", () => {
	const { node, field } = permissions();
	node.inputs.providerId = { kind: "literal", value: "oh-my-pi" };
	node.inputs.permissionMode = { kind: "literal", value: "default" };
	const { rerender } = render(field());
	expect(screen.getByText(t("agents.permission.terminalOnly", { agent: "Oh My Pi" }))).toBeTruthy();
	rerender(field(false));
	expect(screen.getByText(t("agents.permission.withoutAsking", { agent: "Oh My Pi" }))).toBeTruthy();
	rerender(field(null));
	expect(screen.queryByText(/Oh My Pi/)).toBeNull();
	node.inputs.permissionMode = { kind: "literal", value: "skip_permissions" };
	rerender(field());
	expect(screen.queryByText(t("agents.permission.terminalOnly", { agent: "Oh My Pi" }))).toBeNull();
});

it("doesn't promise questions for a step that inherits a saved bypass", () => {
	const { node, field } = permissions();
	node.inputs.providerId = { kind: "literal", value: "cline" };
	delete node.inputs.permissionMode;
	const asks = t("agents.permission.asks", { agent: "Cline" });
	const { rerender } = render(field(true, true));
	expect(screen.queryByText(asks)).toBeNull();
	rerender(field(true, false));
	expect(screen.getByText(asks)).toBeTruthy();
	node.inputs.permissionMode = { kind: "literal", value: "default" };
	rerender(field(true, true));
	expect(screen.getByText(asks)).toBeTruthy();
});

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
