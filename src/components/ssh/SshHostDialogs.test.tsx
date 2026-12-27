// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	invoke: vi.fn(),
	addServerProject: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("./useSshHostDialogsState", () => ({
	useAddRemoteProjectDialogState: () => ({
		host: {
			id: "windows",
			name: "Windows",
			host: "windows.test",
			user: "dev",
			auth: "auto",
		},
		addServerProject: mocks.addServerProject,
	}),
}));

import { currentLang, setLang, t } from "@/lib/i18n";
import { onOpenSettings } from "@/lib/settings/settingsBus";
import { AddRemoteProjectDialog } from "./SshHostDialogs";

function deferred<T>() {
	let resolve!: (value: T) => void;
	let reject!: (error: Error) => void;
	const promise = new Promise<T>((res, rej) => {
		resolve = res;
		reject = rej;
	});
	return { promise, resolve, reject };
}
function listing(path: string, names = ["Documents", "Downloads"]) {
	return {
		path,
		isRepo: false,
		entries: names.map((name) => ({
			name,
			path: `${path}/${name}`,
			isDir: true,
			isRepo: false,
		})),
	};
}
function result(command: string, path: string, names?: string[]) {
	return command === "ssh_exec_once"
		? {
				code: 0,
				stdout: `${path}\n__NOGIT__\n${(names ?? ["Documents", "Downloads"]).map((name) => `${name}/`).join("\n")}\n`,
				stderr: "",
			}
		: listing(path, names);
}
beforeEach(() => {
	vi.useFakeTimers();
	mocks.invoke.mockReset();
	mocks.addServerProject.mockReset();
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
});
async function tick(ms = 0) {
	await act(async () => {
		await vi.advanceTimersByTimeAsync(ms);
	});
}

it("opens only the remote home while the first lookup is pending", async () => {
	mocks.invoke.mockReturnValue(new Promise(() => {}));
	render(<AddRemoteProjectDialog hostId="windows" onClose={vi.fn()} />);
	await tick(300);
	expect(mocks.invoke).toHaveBeenCalledTimes(1);
});

it("shows a connection failure without claiming the folder is empty", async () => {
	mocks.invoke.mockRejectedValue(new Error("handshake: timed out"));
	render(<AddRemoteProjectDialog hostId="windows" onClose={vi.fn()} />);
	await tick();
	expect(screen.getByText(/handshake: timed out/)).toBeTruthy();
	expect(screen.queryByText(t("ssh.projectBrowser.empty"))).toBeNull();
	expect(
		screen
			.getByRole("button", { name: t("ssh.projectBrowser.openFolder") })
			.hasAttribute("disabled"),
	).toBe(true);
});

it("does not let a late failed lookup replace a newer successful navigation", async () => {
	const older = deferred<unknown>();
	mocks.invoke
		.mockImplementationOnce((command) =>
			Promise.resolve(result(command, "/home/dev")),
		)
		.mockImplementationOnce(() => older.promise)
		.mockImplementation((command) =>
			Promise.resolve(result(command, "/new", ["current-folder"])),
		);
	render(<AddRemoteProjectDialog hostId="windows" onClose={vi.fn()} />);
	await tick(300);
	fireEvent.change(screen.getByRole("textbox"), { target: { value: "/old/" } });
	await tick(300);
	fireEvent.change(screen.getByRole("textbox"), { target: { value: "/new/" } });
	await tick(300);
	expect(screen.getByRole("button", { name: "current-folder" })).toBeTruthy();
	await act(async () => {
		older.reject(new Error("old lookup timed out"));
	});
	expect(screen.queryByText(/old lookup timed out/)).toBeNull();
	expect(screen.getByRole("button", { name: "current-folder" })).toBeTruthy();
});

it("disables stale folder selection after a failed navigation", async () => {
	mocks.invoke
		.mockImplementationOnce((command) =>
			Promise.resolve(result(command, "/home/dev")),
		)
		.mockRejectedValue(new Error("permission denied"));
	render(<AddRemoteProjectDialog hostId="windows" onClose={vi.fn()} />);
	await tick(300);
	fireEvent.change(screen.getByRole("textbox"), {
		target: { value: "/denied/" },
	});
	await tick(300);
	expect(
		screen
			.getByRole("button", { name: t("ssh.projectBrowser.openFolder") })
			.hasAttribute("disabled"),
	).toBe(true);
});

it("filters Windows paths, enters a folder, and registers the resolved directory", async () => {
	mocks.invoke.mockImplementation((_command, args) =>
		Promise.resolve(
			args.path === "C:/Users/dev/Documents"
				? listing(args.path, ["work"])
				: listing("C:/Users/dev"),
		),
	);
	const project = { id: "chosen", path: "C:/Users/dev/Documents" };
	mocks.addServerProject.mockResolvedValue({ project, untrusted: null });
	const onResolved = vi.fn();
	const onClose = vi.fn();
	render(
		<AddRemoteProjectDialog
			hostId="windows"
			onClose={onClose}
			onResolved={onResolved}
		/>,
	);
	await tick();
	fireEvent.change(screen.getByRole("textbox"), {
		target: { value: "C:\\Users\\dev\\Doc" },
	});
	await tick(300);
	expect(mocks.invoke).toHaveBeenCalledTimes(1);
	expect(screen.queryByRole("button", { name: "Downloads" })).toBeNull();
	fireEvent.click(screen.getByRole("button", { name: "Documents" }));
	await tick();
	expect((screen.getByRole("textbox") as HTMLInputElement).value).toBe(
		"C:/Users/dev/Documents/",
	);
	fireEvent.click(
		screen.getByRole("button", { name: t("ssh.projectBrowser.openFolder") }),
	);
	await tick();
	expect(mocks.addServerProject).toHaveBeenCalledWith(
		"windows",
		"C:/Users/dev/Documents",
	);
	expect(onResolved).toHaveBeenCalledWith(project);
	expect(onClose).toHaveBeenCalledTimes(1);
});

it("invalidates a pending result as soon as a new path is typed", async () => {
	const older = deferred<unknown>();
	mocks.invoke
		.mockImplementationOnce(() => Promise.resolve(listing("/home/dev")))
		.mockReturnValueOnce(older.promise)
		.mockResolvedValue(listing("/new", ["new-folder"]));
	render(<AddRemoteProjectDialog hostId="windows" onClose={vi.fn()} />);
	await tick();
	fireEvent.change(screen.getByRole("textbox"), { target: { value: "/old/" } });
	await tick(300);
	fireEvent.change(screen.getByRole("textbox"), { target: { value: "/new/" } });
	await act(async () => {
		older.resolve(listing("/old", ["old-folder"]));
	});
	expect(screen.queryByRole("button", { name: "old-folder" })).toBeNull();
	expect(
		screen
			.getByRole("button", { name: t("ssh.projectBrowser.openFolder") })
			.hasAttribute("disabled"),
	).toBe(true);
	await tick(300);
	expect(screen.getByRole("button", { name: "new-folder" })).toBeTruthy();
});

it("can retry project registration without reloading a valid listing", async () => {
	mocks.invoke.mockResolvedValue(listing("/home/dev"));
	mocks.addServerProject
		.mockRejectedValueOnce(new Error("connection lost during registration"))
		.mockResolvedValue({ project: { id: "chosen" }, untrusted: null });
	const onClose = vi.fn();
	render(<AddRemoteProjectDialog hostId="windows" onClose={onClose} />);
	await tick();
	fireEvent.click(
		screen.getByRole("button", { name: t("ssh.projectBrowser.openFolder") }),
	);
	await tick();
	expect(screen.getByText(/connection lost during registration/)).toBeTruthy();
	fireEvent.click(
		screen.getByRole("button", { name: t("ssh.projectBrowser.openFolder") }),
	);
	await tick();
	expect(mocks.addServerProject).toHaveBeenCalledTimes(2);
	expect(onClose).toHaveBeenCalledTimes(1);
});

it("says why a server didn't take the trust, and goes on with the project (#4448)", async () => {
	mocks.invoke.mockResolvedValue(listing("/srv/cedar"));
	const project = { id: "chosen", path: "/srv/cedar" };
	mocks.addServerProject.mockResolvedValue({ project, untrusted: { reason: "shared_folder", profileId: "box" } });
	const onResolved = vi.fn();
	const onClose = vi.fn();
	render(<AddRemoteProjectDialog hostId="windows" onClose={onClose} onResolved={onResolved} />);
	await tick();
	fireEvent.click(screen.getByRole("button", { name: t("ssh.projectBrowser.openFolder") }));
	await tick();
	expect(screen.getByText(t("ssh.projectUntrusted.asksEach"))).toBeTruthy();
	expect(screen.queryByRole("button", { name: t("ssh.projectUntrusted.openServers") })).toBeNull();
	expect(screen.getByText(t("ssh.projectUntrusted.sharedFolder", { server: "Windows" }))).toBeTruthy();
	expect(screen.getByRole("dialog").textContent).toContain("/srv/cedar");
	expect(onClose).not.toHaveBeenCalled();
	fireEvent.click(screen.getByRole("button", { name: t("common.done") }));
	expect(onResolved).toHaveBeenCalledWith(project);
	expect(onClose).toHaveBeenCalledTimes(1);
});

it.each([
	["other_app", "asksFirst", "Trust, then Replace and trust."],
	["other_window", "asksFirst", "Only Dure's main window"],
	["no_host_key", "asksFirst", "Accept the server's key", "Open Servers"],
	["older_server", "asksFirst", "Dure on Windows is older", "Open Servers"],
	["unconfirmed_server", "asksFirst", "hasn't confirmed that this is Windows", "Open Servers"],
	["shared_folder", "asksEach", "Other accounts on Windows"],
	["home_folder", "asksEach", "never trusts a home folder"],
	["late_answer", "asksFirst", "Check the clock, then add the project again."],
	["failed", "mayAsk", "Dure couldn't finish recording on Windows"],
])("%s: says when agents ask, why, and leads on where Settings helps (#4448)", async (reason, asks, why, leadsOn?: string) => {
	const before = currentLang();
	setLang("en");
	try {
		mocks.invoke.mockResolvedValue(listing("/srv/cedar"));
		const untrusted = { reason, profileId: "box" };
		mocks.addServerProject.mockResolvedValue({ project: { id: "chosen", path: "/srv/cedar" }, untrusted });
		render(<AddRemoteProjectDialog hostId="windows" onClose={vi.fn()} />);
		await tick();
		fireEvent.click(screen.getByRole("button", { name: t("ssh.projectBrowser.openFolder") }));
		await tick();
		const shown = screen.getByRole("dialog").textContent;
		expect(shown).toContain(t(`ssh.projectUntrusted.${asks}`));
		expect(shown).toContain(why);
		expect(shown).not.toMatch(/[{}]/);
		expect(screen.queryByRole("button", { name: "Open Servers" }) !== null).toBe(leadsOn !== undefined);
	} finally {
		setLang(before);
	}
});

it("leads to the server's row in Settings, out of every dialog (#4448)", async () => {
	mocks.invoke.mockResolvedValue(listing("/srv/cedar"));
	const untrusted = { reason: "older_server", profileId: "box" };
	mocks.addServerProject.mockResolvedValue({ project: { id: "chosen", path: "/srv/cedar" }, untrusted });
	const onClose = vi.fn();
	const onLeave = vi.fn();
	const opened = vi.fn();
	const stop = onOpenSettings(opened);
	render(<AddRemoteProjectDialog hostId="windows" onClose={onClose} onLeave={onLeave} />);
	await tick();
	fireEvent.click(screen.getByRole("button", { name: t("ssh.projectBrowser.openFolder") }));
	await tick();
	expect(document.activeElement).toBe(screen.getByRole("button", { name: t("common.done") }));
	fireEvent.click(screen.getByRole("button", { name: t("ssh.projectUntrusted.openServers") }));
	expect(onLeave).toHaveBeenCalledTimes(1);
	expect(onClose).not.toHaveBeenCalled();
	expect(opened).toHaveBeenCalledExactlyOnceWith("backends", { server: "box" });
	stop();
});

it("says whether the chosen folder itself holds a repository", async () => {
	mocks.invoke.mockResolvedValue({ ...listing("/srv/cedar"), isRepo: true });
	const onChoosePath = vi.fn();
	render(<AddRemoteProjectDialog hostId="windows" onClose={vi.fn()} onChoosePath={onChoosePath} />);
	await tick(300);
	fireEvent.click(screen.getByRole("button", { name: t("ssh.projectBrowser.openFolder") }));
	await tick();
	expect(onChoosePath).toHaveBeenCalledExactlyOnceWith("/srv/cedar", true);
});
