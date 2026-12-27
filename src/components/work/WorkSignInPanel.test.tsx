// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { SignInTerminalFooter } from "./WorkSignInPanel";
import { setLang, t } from "@/lib/i18n";

afterEach(() => {
	cleanup();
	setLang("ko");
});

it.each([true, false])("explains when to close the terminal and offers the right action (setup %s)", (setup) => {
	setLang("en");
	const onClose = vi.fn();
	render(<SignInTerminalFooter setup={setup} failed={undefined} onRetry={vi.fn()} onClose={onClose} variant="dialog" />);
	const manual = "Once you have answered the questions, close this window.";
	const automatic = t("agents.signIn.terminal.closesWhenFinished");
	expect(screen.getByText(setup ? manual : automatic)).toBeTruthy();
	expect(screen.queryByText(setup ? automatic : manual)).toBeNull();
	fireEvent.click(screen.getByRole("button", { name: t(setup ? "common.done" : "common.cancel") }));
	expect(onClose).toHaveBeenCalledOnce();
});
