// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";

const { renameAccountMock } = vi.hoisted(() => ({
	renameAccountMock: vi.fn(
		async (_id: string, _name: string): Promise<"renamed" | "taken" | "failed"> =>
			"renamed",
	),
}));
vi.mock("@/lib/agents/accountRename", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/agents/accountRename")>()),
	renameAccount: renameAccountMock,
}));

import { accountNameRefusal } from "@/lib/agents/accountRename";
import type { AccountProfile } from "@/types";
import { AccountNameEditor } from "./AccountNameEditor";

const work: AccountProfile = {
	id: "acc-work",
	provider: "codex",
	name: "Work",
	dir: "/tmp/codex-work",
};

beforeEach(() => renameAccountMock.mockClear());
afterEach(cleanup);

// The parent closes the field when it ends; here it stays mounted, so a
// blur after Enter or Escape reaches the editor as it can in the app.
const editor = () => {
	const onClose = vi.fn();
	const setError = vi.fn();
	render(<AccountNameEditor account={work} onClose={onClose} setError={setError} />);
	return { input: screen.getByDisplayValue("Work"), onClose, setError };
};

it("saves a name once when Enter is followed by leaving the field (#2659)", async () => {
	const { input, onClose } = editor();
	fireEvent.change(input, { target: { value: " Office " } });
	fireEvent.keyDown(input, { key: "Enter" });
	fireEvent.blur(input);
	expect(renameAccountMock).toHaveBeenCalledTimes(1);
	expect(renameAccountMock).toHaveBeenCalledWith("acc-work", "Office");
	expect(onClose).toHaveBeenCalledTimes(1);
});

it("saves nothing on Escape, even when the field then loses focus", () => {
	const { input, onClose } = editor();
	fireEvent.change(input, { target: { value: "Office" } });
	fireEvent.keyDown(input, { key: "Escape" });
	fireEvent.blur(input);
	expect(renameAccountMock).not.toHaveBeenCalled();
	expect(onClose).toHaveBeenCalledTimes(1);
});

it("puts a refusal under the account's provider and clears it once a name is kept", async () => {
	const { input, setError } = editor();
	renameAccountMock.mockResolvedValueOnce("taken");
	fireEvent.change(input, { target: { value: "home" } });
	fireEvent.keyDown(input, { key: "Enter" });
	await vi.waitFor(() => expect(setError).toHaveBeenCalledTimes(1));
	const [update] = setError.mock.calls[0];
	expect(update(null)).toEqual({
		provider: "codex",
		message: accountNameRefusal("codex", "home", "taken"),
	});

	cleanup();
	const kept = editor();
	fireEvent.keyDown(kept.input, { key: "Enter" });
	await vi.waitFor(() => expect(kept.setError).toHaveBeenCalledTimes(1));
	const [clear] = kept.setError.mock.calls[0];
	expect(clear({ provider: "codex", message: "old" })).toBeNull();
	const other = { provider: "claude", message: "other" };
	expect(clear(other)).toBe(other);
});
