import { describe, expect, it, vi } from "vitest";
import {
	createTerminalPaste,
	MAX_PASTE_IMAGE_BYTES,
	readTerminalClipboard,
	stagePastedImage,
} from "./terminalPaste";
import { t } from "./i18n";

const invoked = vi.hoisted(() => vi.fn(async () => ["/tmp/agent-ide-drop-1/0-pasted-image.png"]));
vi.mock("@tauri-apps/api/core", () => ({ invoke: invoked, isTauri: () => false }));

const image = () => {
	const bytes = new Uint8Array([137, 80, 78, 71]);
	const blob = new Blob([bytes], { type: "image/png" });
	Object.defineProperty(blob, "arrayBuffer", {
		value: async () => bytes.buffer,
	});
	return blob;
};
const setup = () => {
	let active = true;
	const deps = {
		active: () => active,
		send: vi.fn(),
		notice: vi.fn(),
		stageImage: vi.fn(async () => ["/tmp/private/pasted image.png"]),
		read: vi.fn(),
	};
	return {
		deps,
		paste: createTerminalPaste(deps),
		leave: () => {
			active = false;
		},
	};
};

describe("attachment-owned paste", () => {
	it("keeps text verbatim without submitting or applying bracketed paste twice", async () => {
		const { deps, paste } = setup();
		await paste({ kind: "text", text: "한글\nsecond line\t" });
		expect(deps.send).toHaveBeenCalledExactlyOnceWith("한글\nsecond line\t");
		expect(deps.stageImage).not.toHaveBeenCalled();
		expect(deps.read).not.toHaveBeenCalled();
	});
	it("saves image bytes before inserting the quoted receiving-computer path", async () => {
		const { deps, paste } = setup();
		await paste({ kind: "image", image: image() });
		expect(deps.stageImage).toHaveBeenCalledExactlyOnceWith({
			fileName: "pasted-image.png",
			dataB64: "iVBORw==",
		});
		expect(deps.send).toHaveBeenCalledExactlyOnceWith(
			"'/tmp/private/pasted image.png' ",
		);
		expect(deps.stageImage.mock.invocationCallOrder[0]).toBeLessThan(
			deps.send.mock.invocationCallOrder[0],
		);
	});
	it("does not stage clipboard contents after leaving the attachment during system permission", async () => {
		const { deps, paste, leave } = setup();
		let read!: (value: unknown) => void;
		deps.read.mockReturnValue(
			new Promise((resolve) => {
				read = resolve;
			}),
		);
		const pending = paste();
		expect(deps.read).toHaveBeenCalledOnce();
		leave();
		read({ kind: "image", image: image() });
		await pending;
		expect(deps.stageImage).not.toHaveBeenCalled();
		expect(deps.send).not.toHaveBeenCalled();
	});
	it("does not paste a late upload receipt or start a second transfer", async () => {
		const { deps, paste, leave } = setup();
		let uploaded!: (paths: string[]) => void;
		deps.stageImage.mockImplementation(
			() =>
				new Promise((resolve) => {
					uploaded = resolve;
				}),
		);
		const pending = paste({ kind: "image", image: image() });
		await vi.waitFor(() => expect(deps.stageImage).toHaveBeenCalledOnce());
		await paste({ kind: "image", image: image() });
		expect(deps.stageImage).toHaveBeenCalledOnce();
		leave();
		uploaded(["/tmp/exact-session/image.png"]);
		await pending;
		expect(deps.send).not.toHaveBeenCalled();
	});
	it("does not read the clipboard for an inactive or read-only attachment", async () => {
		const { deps, paste, leave } = setup();
		leave();
		await paste();
		expect(deps.read).not.toHaveBeenCalled();
	});
	it("refuses oversized images before serialization or upload", async () => {
		const { deps, paste } = setup();
		const blob = image();
		Object.defineProperty(blob, "size", { value: MAX_PASTE_IMAGE_BYTES + 1 });
		await paste({ kind: "image", image: blob });
		expect(deps.stageImage).not.toHaveBeenCalled();
		expect(deps.send).not.toHaveBeenCalled();
		expect(deps.notice).toHaveBeenCalledWith(
			"Images must be 10 MB or smaller.",
		);
	});
	it("refuses invalid paths rather than injecting a line break into the terminal", async () => {
		const { deps, paste } = setup();
		deps.stageImage.mockResolvedValue(["/tmp/image\nrun command"]);
		await paste({ kind: "image", image: image() });
		expect(deps.send).not.toHaveBeenCalled();
	});
	it("reads image representation before accompanying text", async () => {
		const getType = vi.fn(async () => image());
		const previous = Object.getOwnPropertyDescriptor(navigator, "clipboard");
		Object.defineProperty(navigator, "clipboard", {
			configurable: true,
			value: {
				read: async () => [{ types: ["text/plain", "image/png"], getType }],
			},
		});
		try {
			expect((await readTerminalClipboard())?.kind).toBe("image");
			expect(getType).toHaveBeenCalledExactlyOnceWith("image/png");
		} finally {
			if (previous) Object.defineProperty(navigator, "clipboard", previous);
			else Reflect.deleteProperty(navigator, "clipboard");
		}
	});
});

describe("staging a pasted picture", () => {
	const file = { fileName: "pasted-image.png", dataB64: "iVBORw==" };
	const session = {
		session_id: "s-1",
		session_name: null,
		workspace_id: "ws-1",
		session_class: "managed",
		lifecycle: "ready",
		provider_id: "claude",
		runner_principal: "me",
		runner_instance: "runner",
		channel_epoch: "1",
		host_instance_id: "host",
		terminal_epoch: "terminal-1",
		capabilities: [],
		ready: true,
	};
	const hubs = (pasteImages: boolean) => [
		{
			hubId: "SHA256:a",
			hubLabel: "MacBook",
			reachable: true,
			sessions: [{ ...session, box_id: "this-laptop", box_label: "MacBook", paste_images: pasteImages }],
		},
	];

	it("asks the computer that saves it for the session at the attached terminal", async () => {
		invoked.mockClear();
		await expect(
			stagePastedImage(file, { hubs: hubs(true), session, terminalEpoch: "terminal-2" }),
		).resolves.toEqual(["/tmp/agent-ide-drop-1/0-pasted-image.png"]);
		expect(invoked).toHaveBeenLastCalledWith("hub_stage_session_file", {
			id: "SHA256:a",
			sessionId: "s-1",
			file,
			at: { boxId: "this-laptop", workspaceId: "ws-1", terminalEpoch: "terminal-2" },
		});
	});

	it("asks the screen's server, and a computer only when that server is too old", async () => {
		invoked.mockClear();
		invoked.mockRejectedValueOnce({ code: "session_file_server_update_required", message: "old" });
		const pasted = { hubs: hubs(false), session, terminalEpoch: "terminal-2", screen: { kind: "ssh" as const, id: "server-1" } };
		await expect(stagePastedImage(file, pasted)).resolves.toEqual([
			"/tmp/agent-ide-drop-1/0-pasted-image.png",
		]);
		expect(invoked.mock.calls).toEqual([
			["ssh_stage_session_file", { serverId: "server-1", session, terminalEpoch: "terminal-2", file }],
			["hub_stage_session_file", { id: "SHA256:a", sessionId: "s-1", file, at: null }],
		]);

		// A server that needs updating says so when nothing is left to try.
		invoked.mockClear();
		invoked.mockRejectedValueOnce({ code: "session_file_server_update_required", message: "old" });
		await expect(stagePastedImage(file, { ...pasted, hubs: [] })).rejects.toThrow(
			t("terminal.paste.updateServer"),
		);

		// Any other refusal is the answer.
		invoked.mockClear();
		const refused = { code: "session_file_refused", message: "No such session" };
		invoked.mockRejectedValueOnce(refused);
		await expect(stagePastedImage(file, pasted)).rejects.toEqual(refused);
		expect(invoked).toHaveBeenCalledOnce();
	});

	it("says a computer is needed when nothing would take it", async () => {
		invoked.mockClear();
		await expect(
			stagePastedImage(file, { hubs: [], session, terminalEpoch: "terminal-2" }),
		).rejects.toThrow(t("terminal.paste.desktopRequired"));
		expect(invoked).not.toHaveBeenCalled();
	});
});
