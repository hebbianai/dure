// @vitest-environment jsdom
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { CredentialAccountMenu } from "@/components/agents/CredentialAccountMenu";
import { t } from "@/lib/i18n";

// The New agent picker offers a remote backend's logins with the command that
// adds one there (#1432).
const command = "dure accounts add codex --backend build-box";
const signedOut = { signedIn: false, usage: null };
const menu = (
	overrides: Partial<Parameters<typeof CredentialAccountMenu>[0]> = {},
) => (
	<CredentialAccountMenu
		open
		onOpenChange={vi.fn()}
		trigger={<button type="button">Account</button>}
		provider="codex"
		accounts={[]}
		currentAccountId={null}
		hostName="build-box"
		disabled={false}
		addLogin={command}
		onSwitch={vi.fn()}
		{...overrides}
	/>
);
afterEach(cleanup);

it("names the next step when the backend has no login, as copyable text", async () => {
	render(menu());
	const shown = await screen.findByRole("menu");
	expect(shown.textContent).toContain(
		t("agents.account.addHostLogin", { host: "build-box" }),
	);
	expect(
		within(shown).getByRole("button", {
			name: t("onboarding.checklist.copyCommand", { command }),
		}),
	).toBeTruthy();
});

it("repeats it under the logins only while every one is signed out", async () => {
	const work = { id: "work", name: "work", reading: signedOut };
	const view = render(menu({ accounts: [work] }));
	expect((await screen.findByRole("menu")).textContent).toContain(command);
	view.rerender(
		menu({
			accounts: [
				work,
				{ id: "home", name: "home", reading: { signedIn: true, usage: null } },
			],
		}),
	);
	expect(screen.getByRole("menu").textContent).not.toContain(command);
});

it("waits with it until the logins are read", async () => {
	render(menu({ loadFailure: { message: "Couldn't read", retry: vi.fn() } }));
	expect((await screen.findByRole("menu")).textContent).not.toContain(command);
});
