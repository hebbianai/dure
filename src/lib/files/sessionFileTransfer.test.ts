import { beforeEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import { ExternalFileDropError } from "@/lib/files/externalFileDrop";
import {
	saveChatSessionAttachments,
	saveSessionFiles,
	saveTerminalSessionAttachments,
	saveTerminalSessionFiles,
} from "./sessionFileTransfer";

const mocks = vi.hoisted(() => ({
	trust: vi.fn(),
	upload: vi.fn(),
	save: vi.fn(),
	route: vi.fn(),
	chat: vi.fn(),
}));
vi.mock("@/lib/ipc", async (original) => {
	const real = await original<typeof import("@/lib/ipc")>();
	return {
		...real,
		prepareTrustedSshTarget: mocks.trust,
		uploadSshFilesToTempDirectory: mocks.upload,
		saveTempFiles: mocks.save,
		routeSessionFiles: mocks.route,
		saveChatAttachments: mocks.chat,
	};
});
const host = {
	id: "remote",
	name: "Remote",
	host: "remote.test",
	port: 2222,
	user: "agent",
	auth: "key" as const,
	keyPath: "/tmp/fixture-key",
};
const target = {
	schemaVersion: 1,
	hostId: host.id,
	host: host.host,
	port: host.port,
	user: host.user,
	auth: host.auth,
	keyPath: host.keyPath,
	hostKeyFingerprints: ["SHA256:abcdefghijklmnop"],
};
const files = [{ fileName: "element.png", dataB64: "cG5n" }];
beforeEach(() => {
	mocks.trust.mockReset().mockResolvedValue(target);
	mocks.upload.mockReset().mockResolvedValue(["/tmp/remote/element.png"]);
	mocks.save.mockReset().mockResolvedValue(["/tmp/local/element.png"]);
	mocks.route.mockReset().mockResolvedValue(["/tmp/destination/element.png"]);
	useStore.setState({ sshHosts: [{ ...host }] });
});

it.each([undefined, "remote"])(
	"resolves files on the receiving session after staging on %s",
	async (hostId) => {
		const session = {
			sessionId: "shell",
			workspaceId: "workspace",
			terminalEpoch: "epoch",
		};
		await expect(saveSessionFiles(hostId, files, session)).resolves.toEqual([
			"/tmp/destination/element.png",
		]);
		expect(mocks.route).toHaveBeenCalledWith({
			...session,
			paths: [hostId ? "/tmp/remote/element.png" : "/tmp/local/element.png"],
			...(hostId
				? {
						opts: {
							host: host.host,
							port: host.port,
							user: host.user,
							auth: host.auth,
							keyPath: host.keyPath,
							hostKeyFingerprints: target.hostKeyFingerprints,
						},
					}
				: {}),
		});
	},
);

it("does not return staged paths when the SSH route cannot be established", async () => {
	mocks.route.mockRejectedValue(
		new Error("session_file_ssh_config_unavailable"),
	);
	await expect(
		saveSessionFiles(undefined, files, {
			sessionId: "shell",
			workspaceId: "workspace",
			terminalEpoch: "epoch",
		}),
	).rejects.toThrow("session_file_ssh_config_unavailable");
});
it.each([
	[
		"session_file_process_unavailable: bounded process table sampling failed at process_exit",
		"files.transfer.processUnavailable",
	],
	["session_file_ssh_changed", "files.transfer.sessionChanged"],
	["session_file_ssh_options_unsupported", "files.transfer.sshRouteUnsupported"],
	[
		"session_file_ssh_transfer_unsupported",
		"files.transfer.sshTransferUnsupported",
	],
])("explains the route's refusal %s instead of its code", async (code, message) => {
	mocks.route.mockRejectedValue(code);
	await expect(
		saveSessionFiles(undefined, files, {
			sessionId: "shell",
			workspaceId: "workspace",
			terminalEpoch: "epoch",
		}),
	).rejects.toThrow(t(message));
});
it("pins uploaded bytes to the existing trusted SSH authority", async () => {
	await expect(saveSessionFiles(host.id, files)).resolves.toEqual([
		"/tmp/remote/element.png",
	]);
	expect(mocks.trust).toHaveBeenCalledWith([host], host.id);
	expect(mocks.upload).toHaveBeenCalledWith(
		expect.objectContaining({
			hostKeyFingerprints: target.hostKeyFingerprints,
			host: host.host,
			keyPath: host.keyPath,
		}),
		files,
	);
});
it("refuses an unenrolled host before uploading bytes", async () => {
	mocks.trust.mockRejectedValueOnce(new Error("remote_hmux_host_untrusted"));
	await expect(saveSessionFiles(host.id, files)).rejects.toThrow(
		"remote_hmux_host_untrusted",
	);
	expect(mocks.upload).not.toHaveBeenCalled();
});
it("refuses a host edit while its trust is being resolved", async () => {
	mocks.trust.mockImplementationOnce(async () => {
		useStore.setState({ sshHosts: [{ ...host, host: "replacement.test" }] });
		return target;
	});
	await expect(saveSessionFiles(host.id, files)).rejects.toThrow(
		"session_file_host_changed",
	);
	expect(mocks.upload).not.toHaveBeenCalled();
});
it("keeps a host rename valid during trust resolution", async () => {
	mocks.trust.mockImplementationOnce(async () => {
		useStore.setState({ sshHosts: [{ ...host, name: "Renamed" }] });
		return target;
	});
	await saveSessionFiles(host.id, files);
	expect(mocks.upload).toHaveBeenCalledTimes(1);
});
it("saves local files without resolving SSH trust", async () => {
	await expect(saveSessionFiles(undefined, files)).resolves.toEqual([
		"/tmp/local/element.png",
	]);
	expect(mocks.trust).not.toHaveBeenCalled();
	expect(mocks.upload).not.toHaveBeenCalled();
});

it("withholds paths after the SSH host changes during routing", async () => {
	mocks.route.mockImplementationOnce(async () => {
		useStore.setState({ sshHosts: [{ ...host, host: "replacement.test" }] });
		return ["/tmp/destination/image.png"];
	});
	await expect(
		saveSessionFiles(host.id, files, {
			sessionId: "shell",
			workspaceId: "workspace",
			terminalEpoch: "epoch",
		}),
	).rejects.toThrow("session_file_host_changed");
});

it("saves files for a terminal session where its program reads them: on the binding's Host, routed to that terminal generation", async () => {
	const local = {
		source: "local" as const,
		hostId: "local" as const,
		sessionId: "agent-session",
		workspaceId: "workspace",
	};
	await expect(
		saveTerminalSessionFiles(local, "epoch-7", files),
	).resolves.toEqual(["/tmp/destination/element.png"]);
	expect(mocks.save).toHaveBeenCalledWith(files);
	expect(mocks.upload).not.toHaveBeenCalled();
	expect(mocks.route).toHaveBeenCalledWith({
		sessionId: "agent-session",
		workspaceId: "workspace",
		terminalEpoch: "epoch-7",
		paths: ["/tmp/local/element.png"],
	});
	mocks.route.mockClear();
	await saveTerminalSessionFiles(
		{ ...local, source: "ssh", hostId: host.id },
		"epoch-8",
		files,
	);
	expect(mocks.upload).toHaveBeenCalledOnce();
	expect(mocks.route).toHaveBeenCalledWith(
		expect.objectContaining({
			sessionId: "agent-session",
			terminalEpoch: "epoch-8",
			paths: ["/tmp/remote/element.png"],
		}),
	);
});

it("keeps a local session's message attachments where the app reads them back, routed to the session; a remote one's on its Host", async () => {
	mocks.chat.mockReset().mockResolvedValue(["/app/chat-attachments/native-x/0-shot.png"]);
	const local = {
		source: "local" as const,
		hostId: "local" as const,
		sessionId: "agent-session",
		workspaceId: "workspace",
	};
	await expect(
		saveTerminalSessionAttachments(local, "epoch-7", files),
	).resolves.toEqual(["/tmp/destination/element.png"]);
	const [key, saved] = mocks.chat.mock.calls[0] ?? [];
	// A directory of its own for each message.
	expect(key).toMatch(/^native-[0-9a-f-]{36}$/);
	expect(saved).toEqual(files);
	expect(mocks.save).not.toHaveBeenCalled();
	expect(mocks.route).toHaveBeenCalledWith({
		sessionId: "agent-session",
		workspaceId: "workspace",
		terminalEpoch: "epoch-7",
		paths: ["/app/chat-attachments/native-x/0-shot.png"],
	});
	mocks.chat.mockClear();
	await saveTerminalSessionAttachments(
		{ ...local, source: "ssh", hostId: host.id },
		"epoch-8",
		files,
	);
	expect(mocks.chat).not.toHaveBeenCalled();
	expect(mocks.upload).toHaveBeenCalledOnce();
});

it("keeps a Chat message's files with the app's chat attachments on this computer, and uploads them to the Host its agent runs on", async () => {
	mocks.chat.mockReset().mockResolvedValue(["C:\\app\\chat-attachments\\interaction-1\\0-element.png"]);
	// This computer's paths are its own, a Windows one included.
	await expect(
		saveChatSessionAttachments({ kind: "this_computer" }, "interaction-1", files),
	).resolves.toEqual(["C:\\app\\chat-attachments\\interaction-1\\0-element.png"]);
	expect(mocks.chat).toHaveBeenCalledWith("interaction-1", files);
	expect(mocks.upload).not.toHaveBeenCalled();

	mocks.chat.mockClear();
	const onHost = { kind: "host", hostId: host.id, hostName: host.name } as const;
	await expect(
		saveChatSessionAttachments(onHost, "interaction-1", files),
	).resolves.toEqual(["/tmp/remote/element.png"]);
	expect(mocks.chat).not.toHaveBeenCalled();
	expect(mocks.route).not.toHaveBeenCalled();

	mocks.upload.mockResolvedValueOnce(["relative/element.png"]);
	await expect(
		saveChatSessionAttachments(onHost, "interaction-1", files),
	).rejects.toBeInstanceOf(ExternalFileDropError);
});

it("answers this computer's paths in its own form, a Windows one included, and a Host's only as / paths (#2521)", async () => {
	const session = {
		sessionId: "shell",
		workspaceId: "workspace",
		terminalEpoch: "epoch",
	};
	const temporary =
		"C:\\Users\\a\\AppData\\Local\\Temp\\agent-ide-drop-1\\0-element.png";
	mocks.save.mockResolvedValue([temporary]);
	mocks.route.mockResolvedValue([temporary]);
	await expect(saveSessionFiles(undefined, files, session)).resolves.toEqual([
		temporary,
	]);
	await expect(saveSessionFiles(undefined, files)).resolves.toEqual([
		temporary,
	]);

	const kept = "\\\\?\\C:\\Users\\a\\.dure\\chat-attachments\\native-1\\element.png";
	mocks.chat.mockReset().mockResolvedValue([kept]);
	mocks.route.mockResolvedValue([kept]);
	await expect(
		saveTerminalSessionAttachments(
			{ source: "local", hostId: "local", ...session },
			"epoch",
			files,
		),
	).resolves.toEqual([kept]);

	mocks.upload.mockResolvedValueOnce([temporary]);
	await expect(saveSessionFiles(host.id, files)).rejects.toBeInstanceOf(
		ExternalFileDropError,
	);
	mocks.route.mockResolvedValueOnce([temporary]);
	await expect(saveSessionFiles(host.id, files, session)).rejects.toBeInstanceOf(
		ExternalFileDropError,
	);
});

it.each([
	["a relative path", ["relative/element.png"]],
	["a path with a line break", ["/tmp/element.png\nexit"]],
	["fewer paths than files", []],
	["more paths than files", ["/tmp/a.png", "/tmp/b.png"]],
])(
	"refuses an answer it could not type into a terminal: %s",
	async (_case, answer) => {
		const session = {
			sessionId: "shell",
			workspaceId: "workspace",
			terminalEpoch: "epoch",
		};
		mocks.route.mockResolvedValue(answer);
		await expect(saveSessionFiles(undefined, files, session)).rejects.toThrow(
			expect.objectContaining({ code: "invalid_backend_result" }),
		);
		await expect(saveSessionFiles(host.id, files, session)).rejects.toThrow(
			expect.objectContaining({ code: "invalid_backend_result" }),
		);
		await expect(
			saveTerminalSessionAttachments(
				{ source: "local", hostId: "local", sessionId: "shell", workspaceId: "workspace" },
				"epoch",
				files,
			),
		).rejects.toThrow(expect.objectContaining({ code: "invalid_backend_result" }));
		mocks.chat.mockReset().mockResolvedValue(answer);
		await expect(
			saveChatSessionAttachments({ kind: "this_computer" }, "interaction-1", files),
		).rejects.toThrow(expect.objectContaining({ code: "invalid_backend_result" }));
	},
);
