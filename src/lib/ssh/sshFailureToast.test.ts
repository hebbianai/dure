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
import { sshRefusalSteps } from "./sshRefusalSteps";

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

it("starts with what to do first where there are more steps, and shows the rest", async () => {
	const refusal = { message: "Changed.", steps: [step(), step("ssh-keygen -R db"), step("ssh -- db")] };
	mocks.refusal.mockResolvedValue(refusal);
	await showSshFailureToast(new Error("x"), report, { paneId: "pane-1" });
	const shown = ["Could not open db: Changed.\nDo this.", { paneId: "pane-1", action: { label: "Show steps", run: expect.any(Function) } }];
	expect(mocks.toast).toHaveBeenCalledExactlyOnceWith(...shown);
	expect(mocks.typed).not.toHaveBeenCalled();

	const steps = vi.fn();
	const unsubscribe = sshRefusalSteps.subscribe(steps);
	mocks.toast.mock.calls[0]?.[1].action.run();
	expect(steps).toHaveBeenCalledExactlyOnceWith({ refusal, onLeave: expect.any(Function) });
	// A step that opened a terminal leaves the next one a click away.
	steps.mock.calls[0]?.[0].onLeave();
	expect(mocks.toast).toHaveBeenCalledTimes(2);
	expect(mocks.toast).toHaveBeenLastCalledWith(...shown);
	unsubscribe();
});

it("reports any other failure in its own words", async () => {
	mocks.refusal.mockResolvedValue(null);
	await showSshFailureToast(new Error("timed out"), report);
	expect(mocks.toast).toHaveBeenCalledWith("Could not open db: timed out", undefined);
});
