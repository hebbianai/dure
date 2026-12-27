import { afterEach, expect, it, vi } from "vitest";
import {
	clearDureProviderCredentialProfileName,
	renameDureProviderCredentialProfile,
} from "@/lib/ipc/dureAccountNames";

const request = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureBackend", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureBackend")>()),
	createDureBackendRequester: () => request,
}));
afterEach(() => request.mockReset());

// The backend refuses a field it doesn't know (`deny_unknown_fields`), so
// each request carries exactly the fields it reads.

it("names a login with exactly the fields the backend reads, and returns the name it keeps", async () => {
	request.mockResolvedValue({
		result: { schemaVersion: 1, name: { credentialGeneration: "g1", name: "Office" } },
	});
	expect(
		await renameDureProviderCredentialProfile({
			providerId: "codex",
			referenceId: "acc-work",
			name: " Office ",
		}),
	).toBe("Office");
	expect(request.mock.calls).toEqual([
		[
			"provider_credential_profile.rename",
			{ schemaVersion: 1, providerId: "codex", referenceId: "acc-work", name: " Office " },
		],
	]);
});

it("forgets a login's name with exactly the fields the backend reads", async () => {
	request.mockResolvedValue({ result: { schemaVersion: 1 } });
	await clearDureProviderCredentialProfileName({ providerId: "codex", referenceId: "acc-work" });
	expect(request.mock.calls).toEqual([
		[
			"provider_credential_profile.clear_name",
			{ schemaVersion: 1, providerId: "codex", referenceId: "acc-work" },
		],
	]);
});

it("takes no answer it can't read as done", async () => {
	request.mockResolvedValue({ result: { schemaVersion: 2 } });
	await expect(
		clearDureProviderCredentialProfileName({ providerId: "codex", referenceId: "acc-work" }),
	).rejects.toMatchObject({ code: "provider_credential_profile_response_invalid" });
	for (const result of [{ schemaVersion: 1 }, { schemaVersion: 1, name: { name: "" } }]) {
		request.mockResolvedValueOnce({ result });
		await expect(
			renameDureProviderCredentialProfile({
				providerId: "codex",
				referenceId: "acc-work",
				name: "Office",
			}),
		).rejects.toMatchObject({ code: "provider_credential_profile_response_invalid" });
	}
});
