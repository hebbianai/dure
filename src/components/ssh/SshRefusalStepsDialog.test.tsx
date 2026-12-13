// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ typed: vi.fn(), open: vi.fn() }));
vi.mock("@/lib/workspace/dock/typedCommandTerminal", () => ({ typedCommandTerminal: mocks.typed }));

import { setLang } from "@/lib/i18n";
import { sshRefusalView } from "@/lib/ssh/sshHostRefusal";
import { sshRefusalSteps } from "@/lib/ssh/sshRefusalSteps";
import { SshRefusalStepsDialog } from "./SshRefusalStepsDialog";

const onLeave = vi.fn();
beforeEach(() => {
	setLang("en");
	vi.clearAllMocks();
	mocks.typed.mockReturnValue(mocks.open);
	render(<SshRefusalStepsDialog />);
	const refusal = sshRefusalView({
		name: "db.corp",
		jumpHost: false,
		reason: "changed",
		onFile: [{ file: "/h/known_hosts", lines: [3], forget: "ssh-keygen -R db.corp -f /h/known_hosts" }],
		connect: "ssh -- db.corp",
	});
	expect(screen.queryByRole("dialog")).toBeNull();
	act(() => sshRefusalSteps.publish({ refusal, onLeave }));
});
afterEach(cleanup);

it("shows every step under what happened, said once", () => {
	const dialog = screen.getByRole("dialog", { name: /db\.corp.* showed a different host key/ });
	expect(screen.getAllByText(/showed a different host key/)).toHaveLength(1);
	expect(dialog.textContent).toMatch(/First ask.*ssh-keygen -R db\.corp.*ssh -- db\.corp/s);
	expect(screen.getAllByRole("button", { name: "Open in terminal" })).toHaveLength(2);
});

it("makes way for the terminal and lets the report come back", () => {
	const [first] = screen.getAllByRole("button", { name: "Open in terminal" });
	fireEvent.click(first as HTMLElement);
	expect(mocks.open).toHaveBeenCalledOnce();
	expect(onLeave).toHaveBeenCalledOnce();
	expect(screen.queryByRole("dialog")).toBeNull();
});

it("is done when the person closes it", () => {
	fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
	expect(screen.queryByRole("dialog")).toBeNull();
	expect(onLeave).not.toHaveBeenCalled();
});
