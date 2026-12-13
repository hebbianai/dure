import { expect, test } from "vitest";
import { notarySubmission, notarytoolCredentials } from "./macos-notarization.mjs";

const appleId = { APPLE_ID: "id@example.invalid", APPLE_PASSWORD: "app-password", APPLE_TEAM_ID: "TEAM123456" };
const apiKey = { APPLE_API_ISSUER: "issuer", APPLE_API_KEY: "KEY123", APPLE_API_KEY_PATH: "/keys/AuthKey.p8" };

test("the API key wins when its path is set, as in the release build step", () => {
	expect(notarytoolCredentials({ ...appleId, ...apiKey })).toEqual([
		"--key", "/keys/AuthKey.p8", "--key-id", "KEY123", "--issuer", "issuer",
	]);
	expect(notarytoolCredentials(appleId)).toEqual([
		"--apple-id", "id@example.invalid", "--password", "app-password", "--team-id", "TEAM123456",
	]);
});

test("an incomplete route names what is missing, never a value", () => {
	expect(() => notarytoolCredentials({ ...appleId, APPLE_PASSWORD: " " })).toThrow(
		"macos_notarization_credentials_incomplete: APPLE_PASSWORD",
	);
	expect(() => notarytoolCredentials({ APPLE_API_KEY_PATH: "/keys/AuthKey.p8" })).toThrow(
		"APPLE_API_ISSUER, APPLE_API_KEY",
	);
	expect(() => notarytoolCredentials({})).toThrow("APPLE_ID, APPLE_PASSWORD, APPLE_TEAM_ID");
});

test("only an accepted submission passes", () => {
	expect(notarySubmission('{"id":"abc","status":"Accepted","message":"ok"}')).toEqual({
		id: "abc", accepted: true, status: "Accepted",
	});
	expect(notarySubmission('{"id":"abc","status":"Invalid"}').accepted).toBe(false);
	expect(() => notarySubmission("Error: HTTP 401")).toThrow("macos_notarization_output_unreadable");
});
