import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import {
	type FolderQuestion,
	giveFolderTrust,
	readFolderQuestions,
	settleFolderQuestion,
	takeBackFolderTrust,
} from "./dureFolderQuestions";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", async (original) => ({
	...(await original<typeof import("@tauri-apps/api/core")>()),
	invoke,
}));

const answered = (result: object, generation = "generation-1") => ({
	schemaVersion: 1,
	backendId: "dure-local",
	backendGeneration: generation,
	routeAuthority: {
		schemaVersion: 1,
		profileId: "local",
		revision: `sha256:${"a".repeat(64)}`,
		backend: { id: "dure-local", generation },
		target: { source: "local", hostId: "local" },
	},
	result: { schemaVersion: 1, ...result },
});

describe("the person's answer", () => {
	it("counts though the questions were read again while the Agent started", async () => {
		let launched: (raw: unknown) => void = () => undefined;
		invoke.mockImplementation((_command, { operation }: { operation: string }) =>
			operation === "agent_spawn.folder_question.settle"
				? new Promise((resolve) => {
						launched = resolve;
					})
				: Promise.resolve(answered({ questions: [] })),
		);
		const settled = settleFolderQuestion({ operationId: "run-1" }, "go_on");
		await expect(readFolderQuestions()).resolves.toEqual([]);
		launched(answered({ receipt: { state: "succeeded" } }));
		await expect(settled).resolves.toEqual({ state: "succeeded" });
	});

	it("counts after the backend was replaced", async () => {
		invoke.mockResolvedValue(answered({ questions: [] }));
		await readFolderQuestions();
		invoke.mockResolvedValue(answered({ receipt: { state: "succeeded" } }, "generation-2"));
		await expect(settleFolderQuestion({ operationId: "run-1" }, "go_on")).resolves.toEqual({
			state: "succeeded",
		});
	});
});

describe("an answer about a folder on a server", () => {
	const scope = { folder: "/srv/cedar", provider: "claude", account: null };
	const asked = { ...scope, operationId: "run-1" } as FolderQuestion;

	it("is signed for the start there, never written on this computer", async () => {
		invoke.mockReset().mockResolvedValue(undefined);
		await giveFolderTrust(asked, true);
		await giveFolderTrust({ ...asked, server: "build-box" }, true);
		const grant = { ...scope, answeredOn: "window", atMs: 5 } as const;
		await takeBackFolderTrust(grant, "build-box", true);
		expect(invoke.mock.calls).toEqual([
			["folder_trust_give", { question: scope }],
			[
				"server_folder_trust_give",
				{ profileId: "build-box", operationId: "run-1", question: scope, replace: true },
			],
			["server_folder_trust_take_back", { profileId: "build-box", grant, replace: true }],
		]);
	});
});

/** Every source file under `folder` whose text matches `pattern`. */
function naming(folder: string, pattern: RegExp): string[] {
	return readdirSync(folder, { recursive: true, encoding: "utf8" })
		.map((file) => join(folder, file).replace(/\\/gu, "/"))
		.filter((file) => /\.(ts|tsx|mjs|json|rs)$/u.test(file) && !/\.test\./u.test(file))
		.filter((file) => pattern.test(readFileSync(file, "utf8")))
		.sort();
}

describe("who can trust a folder", () => {
	// A pane action, a Hub message or a CLI command that reached one of these
	// would let an agent answer for the person.
	it("is only the person, on the main window's card", () => {
		expect(naming("src", /\bgiveFolderTrust\b/u)).toEqual([
			"src/lib/agents/folderQuestions.ts",
			"src/lib/ipc/dureFolderQuestions.ts",
		]);
		expect(naming("src", /\banswerFolderQuestion\b/u)).toEqual([
			"src/components/agents/FolderQuestionCard.tsx",
			"src/lib/agents/folderQuestions.ts",
		]);
		expect(naming("src", /<FolderQuestionCorner\b/u)).toEqual(["src/components/Toaster.tsx"]);
		// Or by adding a folder on a server, never by what registers one for an agent.
		expect(naming("src", /\btrustServerProjects\b/u)).toEqual([
			"src/components/ssh/EarlierProjectsCard.tsx",
			"src/lib/ipc/dureFolderQuestions.ts",
			"src/lib/spaces/projectAdd.ts",
		]);
		expect(naming("src", /<EarlierProjectsCorner\b/u)).toEqual(["src/components/Toaster.tsx"]);
		expect(naming("src", /\baddServerProject\b/u)).toEqual([
			"src/components/ssh/SshHostDialogs.tsx",
			"src/components/ssh/useSshHostDialogsState.ts",
			"src/lib/spaces/projectsStoreSlice.ts",
		]);
		expect(naming("src", /"server_projects_trust"/u)).toEqual([
			"src/lib/ipc/dureFolderQuestions.ts",
		]);
		expect(naming("src", /"(?:server_)?folder_trust_give"/u)).toEqual([
			"src/lib/ipc/dureFolderQuestions.ts",
		]);
	});

	it("is no CLI command, and an operation of a backend only with the app's signature", () => {
		expect(naming("cli", /folder_trust[_.](?:give|take_back)|projects_trust|grant_(?:folder|project)_trust/u)).toEqual([]);
		expect(
			["control-plane", "provider-runtime"].flatMap((crate) =>
				naming(`crates/dure-app/${crate}/src`, /grant_(?:folder|project)_trust|take_back_folder_trust/u),
			),
		).toEqual(["crates/dure-app/control-plane/src/signed_folder_trust.rs"]);
	});
});
