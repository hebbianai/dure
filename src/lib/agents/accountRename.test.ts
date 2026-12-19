import { afterEach, beforeEach, expect, it, vi } from "vitest";

const { register, rename } = vi.hoisted(() => ({
	register: vi.fn(),
	rename: vi.fn(),
}));
vi.mock("@/lib/ipc/dureProviderCredentialProfile", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/ipc/dureProviderCredentialProfile")
	>()),
	registerDureProviderCredentialProfile: register,
	renameDureProviderCredentialProfile: rename,
}));

import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { ACCOUNT_NAME_CAPABILITY } from "@/lib/ipc/dureProviderCredentialProfile";
import { useStore } from "@/store";
import type { AccountProfile } from "@/types";
import { renameAccount } from "./accountRename";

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
	register.mockRejectedValue(refusal("backend_transport_unavailable"));
	expect(await renameAccount("acc-work", "Office")).toBe("failed");
	register.mockResolvedValue({});
	rename.mockRejectedValue(refusal("provider_credential_profile_store_failed"));
	expect(await renameAccount("acc-work", "Office")).toBe("failed");
	expect(names()).toEqual(["Work", "Home"]);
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
