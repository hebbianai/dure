// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";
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

it("keeps providers without logins separate and never claims they share another account's reset", () => {
	const nextRoomAtMs = Date.now() + 3_600_000;
	const full = { ...login, reason: "limit", limit: { window: "weekly" as const, resetsAtMs: nextRoomAtMs } };
	const services = [
		{ providerId: "west", reason: "unconfirmed" },
		{ providerId: "east", reason: "not_listed" },
		{ providerId: "north", reason: "new_reason" },
	];
	const refusal = { logins: [full], services, nextRoomAtMs };
	const { rerender } = render(<WorkProviderRefusal {...props} byKind refusal={refusal} />);
	const time = momentLabel(nextRoomAtMs, Date.now());
	expect(screen.getByText(t("work.new.kindNoRoom"))).toBeTruthy();
	expect(screen.getByText(/Projects/).textContent).toContain(t("work.new.providerUntil", { time }));
	expect(screen.getByText(`west · ${t("work.new.providerUnconfirmed")}`)).toBeTruthy();
	expect(screen.getByText(`east · ${t("work.new.providerNotListed")}`)).toBeTruthy();
	expect(screen.getByText(`north · ${t("work.new.providerUnavailable")}`)).toBeTruthy();
	expect(screen.queryByRole("button")).toBeNull();
	rerender(<WorkProviderRefusal {...props} byKind refusal={{ ...refusal, services: [] }} />);
	expect(screen.getByText(t("work.new.kindAllFull", { time }))).toBeTruthy();
	rerender(<WorkProviderRefusal {...props} refusal={{ logins: [full], nextRoomAtMs }} />);
	expect(screen.getByText(t("work.new.providerAllFull", { time }))).toBeTruthy();
});

it("offers a direct start only for a real login even when a provider reports the same reason", () => {
	const services = [{ providerId: "west", reason: "paid" }];
	const paid = { ...login, reason: "paid" };
	const { rerender } = render(<WorkProviderRefusal {...props} byKind refusal={{ services }} />);
	expect(screen.getByText(`west · ${t("work.new.providerUnavailable")}`)).toBeTruthy();
	expect(screen.queryByRole("button")).toBeNull();
	rerender(<WorkProviderRefusal {...props} byKind refusal={{ logins: [paid], services }} />);
	fireEvent.click(screen.getByRole("button", { name: t("work.new.providerStart", { account: "Projects" }) }));
	expect(props.start).toHaveBeenCalledExactlyOnceWith({ provider: login.providerId, profile: login.executionProfile });
	rerender(<WorkProviderRefusal {...props} byKind refusal={{ logins: [], services: [] }} />);
	expect(screen.getByRole("status").textContent).toBe(t("work.new.kindNoModel"));
	rerender(<WorkProviderRefusal {...props} byKind refusal={{
		logins: [{ ...login, reason: "unsupported" }], services: [{ providerId: "north", reason: "not_listed" }],
	}} />);
	expect(screen.getByText(t("work.new.kindNoModel"))).toBeTruthy();
});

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
