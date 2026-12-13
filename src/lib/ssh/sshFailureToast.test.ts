import { beforeEach, expect, it, vi } from "vitest";
import { setLang } from "@/lib/i18n";

const mocks = vi.hoisted(() => ({ refusal: vi.fn(), open: vi.fn(), typed: vi.fn(), toast: vi.fn() }));
vi.mock("@/lib/ssh/sshHostRefusal", async (original) => ({
	...(await original<typeof import("@/lib/ssh/sshHostRefusal")>()),
	sshRefusalOf: mocks.refusal,
}));
vi.mock("@/lib/workspace/dock/typedCommandTerminal", () => ({ typedCommandTerminal: mocks.typed }));
vi.mock("@/lib/toast", () => ({ showErrorToast: mocks.toast }));

import { showSshFailureToast } from "./sshFailureToast";

const step = (command?: string) => ({ text: "Do this.", command, textToOpen: command && "Open it." });
const report = (detail: string) => `Could not open db: ${detail}`;
beforeEach(() => {
	setLang("en");
	mocks.refusal.mockReset().mockResolvedValue({ message: "No key.", steps: [step("ssh -- db")] });
	mocks.typed.mockReset().mockReturnValue(mocks.open);
	mocks.toast.mockReset();
});

it("brings the one command that fixes a refused Host to a terminal", async () => {
	await showSshFailureToast(new Error("x"), report, { paneId: "pane-1" });
	expect(mocks.typed).toHaveBeenCalledWith("ssh -- db");
	expect(mocks.toast).toHaveBeenCalledWith("Could not open db: No key.\nOpen it.", {
		paneId: "pane-1",
		action: { label: "Open in terminal", run: mocks.open },
	});
});

it("prints the command where no terminal can open", async () => {
	mocks.typed.mockReturnValue(undefined);
	await showSshFailureToast(new Error("x"), report);
	expect(mocks.toast).toHaveBeenCalledWith("Could not open db: No key.\nDo this.\nssh -- db", undefined);
});

it("has no action where the steps belong in order", async () => {
	mocks.refusal.mockResolvedValue({ message: "Not kept.", steps: [step(), step("ssh -- db")] });
	await showSshFailureToast(new Error("x"), report);
	expect(mocks.toast).toHaveBeenCalledWith(
		"Could not open db: Not kept.\nDo this.\nDo this.\nssh -- db",
		undefined,
	);
});

it("reports any other failure in its own words", async () => {
	mocks.refusal.mockResolvedValue(null);
	await showSshFailureToast(new Error("timed out"), report);
	expect(mocks.toast).toHaveBeenCalledWith("Could not open db: timed out", undefined);
});
