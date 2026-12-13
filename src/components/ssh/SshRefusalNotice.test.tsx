// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { setLang } from "@/lib/i18n";

const mocks = vi.hoisted(() => ({ refusal: vi.fn(), write: vi.fn() }));
vi.mock("@/lib/ssh/sshHostRefusal", async (original) => ({
	...(await original<typeof import("@/lib/ssh/sshHostRefusal")>()),
	sshRefusalOf: mocks.refusal,
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: mocks.write }));

import { SshFailure } from "./SshRefusalNotice";

const COMMAND = "ssh -o StrictHostKeyChecking=ask -- db.corp";
const TEXT = "remote_hmux_host_untrusted: db.corp has no enrolled known_hosts key";

beforeEach(() => {
	setLang("en");
	mocks.refusal.mockReset().mockResolvedValue({
		message: "No trusted key.",
		steps: [{ text: "Run this.", command: COMMAND }],
	});
	mocks.write.mockReset().mockResolvedValue(undefined);
});
afterEach(cleanup);

it("shows the refusal with its command to copy, and never the raw text", async () => {
	const retry = vi.fn();
	render(<SshFailure error={TEXT} onRetry={retry}>{TEXT}</SshFailure>);
	expect(screen.queryByText(TEXT)).toBeNull();

	fireEvent.click(await screen.findByRole("button", { name: `Copy ${COMMAND}` }));
	expect(mocks.write).toHaveBeenCalledWith(COMMAND);
	expect(screen.queryByText(TEXT)).toBeNull();

	fireEvent.click(screen.getByRole("button", { name: "Try again" }));
	expect(retry).toHaveBeenCalledOnce();
});

it("leaves any other failure to the screen at once", () => {
	render(<SshFailure error="timed out">the screen's own row</SshFailure>);
	expect(screen.getByText("the screen's own row")).toBeTruthy();
	expect(mocks.refusal).not.toHaveBeenCalled();
});

it("falls back to the screen's own row when the refusal has no parts", async () => {
	mocks.refusal.mockResolvedValue(null);
	render(<SshFailure error={TEXT}>{TEXT}</SshFailure>);
	expect(await screen.findByText(TEXT)).toBeTruthy();
});
