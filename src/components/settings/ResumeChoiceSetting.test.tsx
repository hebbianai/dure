// @vitest-environment jsdom
import { invoke } from "@tauri-apps/api/core";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { testDureBackendProfile, testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { ResumeChoiceSetting } from "./ResumeChoiceSetting";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
beforeEach(() => {
	useBackendCompatibilityStore.setState({ profiles: [testDureBackendProfile("local", "local", {
		offersResumeChoice: true, remembersResumeChoice: true,
	})] });
});
afterEach(() => {
	cleanup();
	useBackendCompatibilityStore.setState({ profiles: [] });
	vi.resetAllMocks();
});

const routeAuthority = testDureBackendRouteAuthority("desk", "gen-1");
const response = (choice: string) => ({
	schemaVersion: 1, backendId: "desk", backendGeneration: "gen-1",
	routeAuthority, result: { schemaVersion: 1, choice },
});

it("hides the preference on a computer that can answer but cannot save", () => {
	useBackendCompatibilityStore.setState({ profiles: [testDureBackendProfile("local", "local", { offersResumeChoice: true })] });
	render(<ResumeChoiceSetting />);
	expect(screen.queryByRole("radiogroup")).toBeNull();
	expect(invoke).not.toHaveBeenCalled();
});

it("changes only the displayed local preference, and Ask me clears it", async () => {
	const request = vi.mocked(invoke);
	request.mockResolvedValueOnce(response("ask"));
	render(<ResumeChoiceSetting />);
	const ask = await screen.findByRole("radio", { name: t("agents.resumeChoice.ask") });
	expect(ask.getAttribute("aria-checked")).toBe("true");
	expect(request).toHaveBeenCalledExactlyOnceWith("dure_backend_request", {
		route: { kind: "selected", profileId: "local" },
		operation: "agent_runtime.resume_choice.get", body: { schemaVersion: 1 },
	});
	let expectedChoice = "ask";
	for (const choice of ["summary", "full", "ask"]) {
		const radio = screen.getByRole("radio", { name: t(`agents.resumeChoice.${choice}`) });
		request.mockResolvedValueOnce(response(choice));
		fireEvent.click(radio);
		await waitFor(() => expect(radio.getAttribute("aria-checked")).toBe("true"));
		expect(request).toHaveBeenLastCalledWith("dure_backend_request", {
			route: { kind: "exact", authority: routeAuthority },
			operation: "agent_runtime.resume_choice.set", body: { schemaVersion: 1, expectedChoice, choice },
		});
		expectedChoice = choice;
	}
});

it("rereads a newer answer after a conflict without repeating the change", async () => {
	const request = vi.mocked(invoke).mockResolvedValueOnce(response("ask"))
		.mockRejectedValueOnce(new Error("changed")).mockResolvedValueOnce(response("summary"));
	render(<ResumeChoiceSetting />);
	fireEvent.click(await screen.findByRole("radio", { name: t("agents.resumeChoice.full") }));
	expect(await screen.findByRole("alert")).toBeTruthy();
	await waitFor(() => expect(screen.getByRole("radio", { checked: true }).textContent).toBe(t("agents.resumeChoice.summary")));
	expect(request).toHaveBeenCalledTimes(3);
});
