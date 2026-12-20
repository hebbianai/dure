import { afterEach, beforeEach, expect, it, vi } from "vitest";

const { clearName, register, rename } = vi.hoisted(() => ({
	clearName: vi.fn(),
	register: vi.fn(),
	rename: vi.fn(),
}));
vi.mock("@/lib/ipc/dureProviderCredentialProfile", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/ipc/dureProviderCredentialProfile")
	>()),
	registerDureProviderCredentialProfile: register,
}));
vi.mock("@/lib/ipc/dureAccountNames", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureAccountNames")>()),
	renameDureProviderCredentialProfile: rename,
	clearDureProviderCredentialProfileName: clearName,
}));

import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { ACCOUNT_NAME_CAPABILITY } from "@/lib/ipc/dureAccountNames";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import { type AccountProfile, PROVIDERS } from "@/types";
import { accountNameRefusal, forgetAccountName, renameAccount } from "./accountRename";

const work: AccountProfile = {
	id: "acc-work",
	provider: "codex",
	name: "Work",
	dir: "/Users/me/.dure/accounts/codex-work",
};
const home: AccountProfile = {
	id: "acc-home",
	provider: "codex",
	name: "Home",
	dir: "/Users/me/.dure/accounts/codex-home",
};
const names = () => useStore.getState().accounts.map(({ name }) => name);
const refusal = (code: string, details?: Record<string, unknown>) =>
	new DureBackendRequestError(code, code, { kind: "transport" }, details);
const refusedForGood = (code: string) =>
	new DureBackendRequestError(code, code, {
		kind: "operation",
		disposition: "terminal",
	});

beforeEach(() => {
	useStore.setState({ accounts: [work, home] });
	register.mockResolvedValue({});
	rename.mockImplementation(async ({ name }: { name: string }) => name);
});
afterEach(() => {
	vi.clearAllMocks();
	useStore.setState({ accounts: [], activeAccounts: {} });
});

it("keeps the new name on this computer's backend, registering the login first (#2659)", async () => {
	expect(await renameAccount("acc-work", "  Office ")).toBe("renamed");
	expect(register).toHaveBeenCalledWith({
		providerId: "codex",
		referenceId: "acc-work",
		profileDirectoryName: "codex-work",
	});
	expect(rename).toHaveBeenCalledWith({
		providerId: "codex",
		referenceId: "acc-work",
		name: "Office",
	});
	expect(names()).toEqual(["Office", "Home"]);
});

it("refuses a name another account of the provider has, in any case", async () => {
	expect(await renameAccount("acc-work", "HOME")).toBe("taken");
	expect(register).not.toHaveBeenCalled();
	rename.mockRejectedValue(refusal("provider_credential_profile_name_taken"));
	expect(await renameAccount("acc-work", "Office")).toBe("taken");
	expect(names()).toEqual(["Work", "Home"]);
});

it("keeps the old name when the backend did not save the new one", async () => {
	// No answer, or a busy queue: the backend may still hold the old name,
	// which the next sync would take back.
	for (const code of ["backend_transport_unavailable", "backend_transport_queue_timeout"]) {
		register.mockRejectedValueOnce(refusal(code));
		expect(await renameAccount("acc-work", "Office")).toBe("failed");
	}
	register.mockRejectedValueOnce(
		new DureBackendRequestError("busy", "busy", {
			kind: "operation",
			disposition: "retry_same",
		}),
	);
	expect(await renameAccount("acc-work", "Office")).toBe("failed");
	register.mockResolvedValue({});
	rename.mockRejectedValue(refusal("provider_credential_profile_store_failed"));
	expect(await renameAccount("acc-work", "Office")).toBe("failed");
	expect(names()).toEqual(["Work", "Home"]);
});

it("names a login of every provider on the backend, and in the app alone one it never registers", async () => {
	const agy: AccountProfile = {
		id: "acc-agy",
		provider: "antigravity",
		name: "Agy",
		dir: "/Users/me/.dure/accounts/antigravity-agy",
	};
	useStore.setState({ accounts: [work, home, agy] });
	expect(await renameAccount("acc-agy", "Personal")).toBe("renamed");
	expect(rename).toHaveBeenCalledWith({
		providerId: "antigravity",
		referenceId: "acc-agy",
		name: "Personal",
	});
	register.mockRejectedValueOnce(
		refusedForGood("provider_credential_profile_unavailable"),
	);
	expect(await renameAccount("acc-work", "Office")).toBe("renamed");
	expect(rename).toHaveBeenCalledTimes(1);
	expect(names()).toEqual(["Office", "Home", "Personal"]);
});

it("renames in the app alone on a backend that keeps no names", async () => {
	rename.mockRejectedValue(
		refusal("backend_transport_capability_missing", {
			capability: ACCOUNT_NAME_CAPABILITY,
		}),
	);
	expect(await renameAccount("acc-work", "Office")).toBe("renamed");
	expect(names()).toEqual(["Office", "Home"]);
});

it("says which account has a refused name, and that an unsaved one keeps the old name", () => {
	expect(accountNameRefusal("codex", "home", "taken")).toBe(
		t("settings.accounts.nameTaken", { provider: PROVIDERS.codex.label, name: "home" }),
	);
	expect(accountNameRefusal("codex", "home", "failed")).toBe(
		t("settings.accounts.renameFailed"),
	);
});

it("forgets the backend's name of a removed account by its ID, and never fails the removal", async () => {
	clearName.mockResolvedValueOnce(undefined);
	await forgetAccountName(work);
	expect(clearName).toHaveBeenCalledWith({ providerId: "codex", referenceId: "acc-work" });
	for (const error of [
		refusedForGood("provider_credential_profile_unregistered"),
		refusal("dure_backend_unreachable"),
	]) {
		clearName.mockRejectedValueOnce(error);
		await expect(forgetAccountName(work)).resolves.toBeUndefined();
	}
});

it("keeps the name of a login the next sync lists again under its folder's ID, and of a login Dure signs in", async () => {
	const ofLogin = (referenceId: string) => ({
		schemaVersion: 1 as const,
		providerId: "codex",
		referenceId,
		credentialGeneration: "credential-v1-work",
	});
	clearName.mockResolvedValue(undefined);
	await forgetAccountName(work, [
		{ providerId: "codex", profiles: [ofLogin("acc-work"), ofLogin("codex-work")] },
	]);
	await forgetAccountName({ id: "acc-agy", provider: "antigravity" });
	expect(clearName).not.toHaveBeenCalled();
	await forgetAccountName(work, [{ providerId: "codex", profiles: [ofLogin("acc-work")] }]);
	expect(clearName).toHaveBeenCalledTimes(1);
});
