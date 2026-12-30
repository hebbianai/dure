// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { WorkProviderRefusal } from "./WorkProviderRefusal";

const fixture = vi.hoisted(() => ({
	open: vi.fn(),
	refresh: vi.fn(),
	registry: vi.fn(),
	accounts: [{ id: "east", provider: "antigravity" as const, dir: "/qa/antigravity-east", name: "Projects" }],
}));
vi.mock("@/components/agents/useSignInDialog", () => ({
	useSignInDialog: () => ({ open: fixture.open, dialog: null }),
}));
vi.mock("@/lib/agents/backendLoginRegistry", () => ({
	useBackendLoginNames: fixture.registry, refreshBackendLogins: fixture.refresh,
}));

const profile = { providerId: "antigravity", referenceId: "east", credentialGeneration: "one" };
const login = {
	providerId: "antigravity", reason: "first_setup_open", accountName: "Projects",
	executionProfile: { kind: "credential_reference" as const, reference_id: "east", credential_generation: "one" },
};
const props = { refusal: { logins: [login] }, disabled: false, start: vi.fn() };
const label = () => t("settings.accounts.finishSetup");
beforeEach(() => {
	vi.clearAllMocks();
	fixture.registry.mockReturnValue({ profiles: [profile] });
});
afterEach(cleanup);

it("opens the existing setup terminal only for the matching local login and never starts the draft", () => {
	const closed = vi.fn();
	render(<WorkProviderRefusal {...props} localSetup={{ accounts: fixture.accounts, onClosed: closed }} />);
	fireEvent.click(screen.getByRole("button", { name: label() }));
	expect(fixture.open).toHaveBeenCalledOnce();
	const setup = fixture.open.mock.calls[0][0];
	expect(setup.action).toEqual({ kind: "antigravity_setup", directory: fixture.accounts[0].dir });
	expect(closed).not.toHaveBeenCalled();
	setup.onTerminalClose();
	expect(fixture.refresh).toHaveBeenCalledWith("local", "antigravity");
	expect(closed).toHaveBeenCalledOnce();
	expect(props.start).not.toHaveBeenCalled();
});

it("offers no local action on a server or for a replaced, missing or mismatched registration", () => {
	const { rerender } = render(<WorkProviderRefusal {...props} />);
	expect(screen.queryByRole("button")).toBeNull();
	expect(fixture.registry).not.toHaveBeenCalled();
	for (const profiles of [[], [{ ...profile, credentialGeneration: "two" }],
		[{ ...profile, referenceId: "other" }], [{ ...profile, providerId: "claude" }]]) {
		fixture.registry.mockReturnValue({ profiles });
		rerender(<WorkProviderRefusal {...props} localSetup={{ accounts: fixture.accounts, onClosed: vi.fn() }} />);
		expect(screen.queryByRole("button")).toBeNull();
	}
	expect(fixture.open).not.toHaveBeenCalled();
});

it("does not ask on a different target if the old setup closes later", () => {
	const closed = vi.fn();
	const { unmount } = render(<WorkProviderRefusal {...props} localSetup={{ accounts: fixture.accounts, onClosed: closed }} />);
	fireEvent.click(screen.getByRole("button", { name: label() }));
	unmount();
	fixture.open.mock.calls[0][0].onTerminalClose();
	expect(closed).not.toHaveBeenCalled();
	expect(props.start).not.toHaveBeenCalled();
});
