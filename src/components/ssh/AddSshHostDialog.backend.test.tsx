// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import type { SshConfigHostDraft } from "@/lib/ssh/sshConfigRegistration";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { AddSshHostDialog } from "./SshHostDialogs";

afterEach(cleanup);

const alias: SshConfigHostDraft = {
	name: "build",
	host: "build.test",
	port: 22,
	user: "dev",
	auth: "auto",
	sshConfigAlias: "build",
	followsSshConfig: true,
};

it.each([
	["windows", "entered by hand", undefined, true],
	["windows", "that follows an SSH config alias", alias, false],
	["macos", "that follows an SSH config alias", alias, true],
] as const)("on %s, a new Host %s is offered a backend where one can be set up", (platform, _how, prefill, offered) => {
	setDesktopPlatform(platform);
	render(<AddSshHostDialog prefill={prefill} onClose={vi.fn()} />);
	expect(screen.queryAllByText(t("ssh.hostDialog.setupBackend"))).toHaveLength(offered ? 1 : 0);
});
