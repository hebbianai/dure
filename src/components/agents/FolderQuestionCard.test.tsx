// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FolderQuestionCorner } from "@/components/agents/FolderQuestionCard";
import { t } from "@/lib/i18n";
import type { DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";
import type { FolderQuestion } from "@/lib/ipc/dureFolderQuestions";
import type { ServerIdNotice } from "@/lib/ipc/serverIds";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";

const answer = vi.hoisted(() =>
	vi.fn(async (..._args: unknown[]): Promise<{ kind: string }> => ({ kind: "ended" })),
);
const ids = vi.hoisted(() => ({
	serverIdNotices: vi.fn(async (): Promise<ServerIdNotice[]> => []),
	confirmServerId: vi.fn(async (_notice: ServerIdNotice) => {}),
}));
vi.mock("@/lib/ipc/serverIds", async (original) => ({
	...(await original<typeof import("@/lib/ipc/serverIds")>()),
	...ids,
}));
const errors = vi.hoisted(() => ({ show: vi.fn() }));
vi.mock("@/lib/toast", async (original) => ({
	...(await original<typeof import("@/lib/toast")>()),
	showErrorToast: errors.show,
}));
vi.mock("@/lib/agents/folderQuestions", async (original) => ({
	...(await original<typeof import("@/lib/agents/folderQuestions")>()),
	answerFolderQuestion: answer,
}));

const folder = `/Users/dev/${"a-long-folder-name/".repeat(12)}cedar`;
const question = (patch: Partial<FolderQuestion> = {}): FolderQuestion => ({
	operationId: "start-1",
	folder,
	provider: "antigravity",
	account: "agy-work",
	agentName: "review",
	askedBy: { agentId: "agent-lead" },
	schedule: null,
	askedAtMs: 1,
	accountGone: false,
	...patch,
});
const card = () => screen.getByRole("region");
const button = (key: string) => within(card()).getByRole("button", { name: t(key) });
const press = (target: HTMLElement) => {
	fireEvent.pointerDown(target);
	fireEvent.click(target, { detail: 1 });
};
const show = (waiting: FolderQuestion[], hidden = false) => (
	<FolderQuestionCorner waiting={waiting} hidden={hidden} />
);

beforeEach(() => {
	vi.useFakeTimers();
	answer.mockClear();
	errors.show.mockClear();
	ids.serverIdNotices.mockReset();
	ids.confirmServerId.mockReset();
});
afterEach(() => {
	cleanup();
	vi.useRealTimers();
});

describe("the card that asks whether to trust a folder", () => {
	it("names the whole folder, the provider, the account, the agent and who asked", () => {
		render(show([question(), question({ operationId: "start-2" })]));
		const text = card().textContent ?? "";
		for (const said of [
			folder,
			t("agents.folderTrust.title", { provider: "Antigravity" }),
			"agy-work",
			t("agents.folderTrust.askedBy", { asker: "agent-lead", agent: "review" }),
			t("agents.folderTrust.effectAntigravity", { where: t("agents.folderTrust.here") }),
			t("agents.folderTrust.more", { count: 1 }),
		])
			expect(text).toContain(said);
		const path = card().querySelector("code");
		expect(path?.textContent).toBe(folder);
		expect(path?.className).not.toMatch(/truncate|line-clamp|text-ellipsis/u);
		// It breaks after a slash only, so no wrap reads as part of a name.
		expect(within(card()).getAllByText("a-long-folder-name")[0].parentElement?.className).toContain(
			"inline-block",
		);
	});

	it("says what trust covers for each provider that asks", () => {
		for (const [provider, effect] of [
			["claude", "agents.folderTrust.effectClaude"],
			["codex", "agents.folderTrust.effectCodex"],
		] as const) {
			render(show([question({ provider })]));
			expect(card().textContent).toContain(t(effect, { where: t("agents.folderTrust.here") }));
			cleanup();
		}
	});

	it("says a Codex answer reaches the accounts only for the person's own login", () => {
		const effect = t("agents.folderTrust.effectCodex");
		const said = () =>
			document.getElementById(card().getAttribute("aria-describedby") ?? "")?.textContent;
		render(show([question({ provider: "codex", account: null })]));
		expect(said()).toBe(
			t("agents.folderTrust.effectCodexOwnLogin", { effect, where: t("agents.folderTrust.here") }),
		);
		expect(card().textContent).toContain(t("settings.trustedFolders.codexOwnLogin"));
		cleanup();
		render(show([question({ provider: "codex", account: "codex-work" })]));
		expect(said()).toBe(effect);
		expect(card().textContent).not.toContain(t("settings.trustedFolders.codexOwnLogin"));
	});

	it("says for a move that it waits for the answer, not that an agent starts", () => {
		render(show([question({ provider: "codex", askedBy: null, moves: true })]));
		const text = card().textContent ?? "";
		expect(text).toContain(t("agents.folderTrust.title", { provider: "Codex" }));
		expect(text).toContain(t("agents.folderTrust.forMove", { agent: "review", provider: "Codex" }));
		expect(text).not.toContain(t("agents.folderTrust.forAgent", { agent: "review" }));
	});

	it("offers only to end a start whose account is gone", async () => {
		const asked = question({ account: null, accountGone: true });
		render(show([asked]));
		await act(() => vi.advanceTimersByTimeAsync(600));
		const text = card().textContent ?? "";
		expect(text).toContain(t("agents.folderTrust.goneEffect"));
		expect(text).toContain(folder);
		// Its login is unknown, so none is named.
		expect(text).not.toContain(t("agents.folderTrust.ownLogin"));
		expect(within(card()).getAllByRole("button")).toHaveLength(1);
		await act(async () => press(button("agents.folderTrust.endStart")));
		expect(answer).toHaveBeenLastCalledWith(asked, false, [asked], false);
	});

	it("says Don't trust pauses the schedule whose run it is, not when only ending it", () => {
		const schedule = { id: "nightly", name: "Nightly review" };
		render(show([question({ askedBy: null, schedule })]));
		expect(card().textContent).toContain(
			t("agents.folderTrust.forSchedule", { schedule: schedule.name }),
		);
		const pauses = button("agents.folderTrust.dontTrust").getAttribute("aria-describedby") ?? "";
		expect(document.getElementById(pauses)?.textContent).toBe(
			t("agents.folderTrust.pausesSchedule"),
		);
		cleanup();
		render(show([question({ schedule, accountGone: true })]));
		expect(card().textContent).not.toContain(t("agents.folderTrust.pausesSchedule"));
	});

	it("takes no focus, and puts Don't trust before Trust", async () => {
		render(show([question()]));
		await act(() => vi.advanceTimersByTimeAsync(600));
		expect(document.activeElement).toBe(document.body);
		expect(
			within(card())
				.getAllByRole("button")
				.map((it) => it.textContent),
		).toEqual([t("agents.folderTrust.dontTrust"), t("agents.folderTrust.trust")]);
	});

	it("answers nothing for a press or a key that came while it was new", async () => {
		render(show([question()]));
		press(button("agents.folderTrust.trust"));
		fireEvent.keyDown(button("agents.folderTrust.trust"), { key: "Enter" });
		await act(() => vi.advanceTimersByTimeAsync(600));
		// The click of the key that went down before the card had stood.
		fireEvent.click(button("agents.folderTrust.trust"), { detail: 0 });
		expect(answer).not.toHaveBeenCalled();
	});

	it("gives the person's answer for this question", async () => {
		const asked = question();
		render(show([asked]));
		await act(() => vi.advanceTimersByTimeAsync(600));
		await act(async () => press(button("agents.folderTrust.trust")));
		expect(answer).toHaveBeenLastCalledWith(asked, true, [asked], false);
		await act(async () => press(button("agents.folderTrust.dontTrust")));
		expect(answer).toHaveBeenLastCalledWith(asked, false, [asked], false);
	});

	it("holds again for the next question and after a modal", async () => {
		const next = question({ operationId: "start-2", folder: "/work/other" });
		const view = render(show([question()]));
		await act(() => vi.advanceTimersByTimeAsync(600));
		view.rerender(show([next]));
		press(button("agents.folderTrust.trust"));
		await act(() => vi.advanceTimersByTimeAsync(600));
		// The same start, about another folder.
		view.rerender(show([{ ...next, folder: "/work/other/.worktrees/one" }]));
		press(button("agents.folderTrust.trust"));
		await act(() => vi.advanceTimersByTimeAsync(600));
		view.rerender(show([next], true));
		expect(screen.queryByRole("region")).toBeNull();
		view.rerender(show([next]));
		press(button("agents.folderTrust.trust"));
		expect(answer).not.toHaveBeenCalled();
	});

	describe("on a server", () => {
		const server = "build-box-with-a-long-name";
		const there = question({ server });
		beforeEach(() => {
			const profiles = [{ id: server, kind: "ssh", target: { source: "ssh" } }];
			useBackendCompatibilityStore.setState({
				profiles: profiles as unknown as DureBackendProfileSummary[],
			});
		});

		it("promises other Codex logins only when the server asks for shared trust", () => {
			const effect = t("agents.folderTrust.effectCodex");
			const where = t("agents.folderTrust.onServer", { server });
			const said = (account: string | null) => {
				render(show([question({ server, provider: "codex", account })]));
				return document.getElementById(card().getAttribute("aria-describedby") ?? "")?.textContent;
			};
			expect(said("codex-work")).toBe(effect);
			cleanup();
			expect(said(null)).toBe(t("agents.folderTrust.effectCodexOwnLogin", { effect, where }));
		});

		it("names the server whole, and as where the trust holds", () => {
			render(show([there]));
			const title = t("agents.folderTrust.titleOnServer", { provider: "Antigravity", server });
			expect(within(card()).getByRole("heading").textContent).toBe(title);
			expect(within(card()).getAllByText(server)[0].className).toContain("whitespace-nowrap");
			const where = t("agents.folderTrust.onServer", { server });
			expect(card().textContent).toContain(t("agents.folderTrust.effectAntigravity", { where }));
			cleanup();
			render(show([question({ server, accountGone: true })]));
			expect(card().textContent).toContain(server);
		});

		const notice: ServerIdNotice = {
			profileId: server,
			said: { ids: { backend: "server-id" } },
			news: "first",
			sharedWith: null,
		};
		const confirm = () => within(card()).getByRole("button", {
			name: `${t("settings.backends.serverId.confirm")}: ${server}`,
		});
		const trust = () => within(card()).queryByRole("button", { name: t("agents.folderTrust.trust") });

		it("offers the server check in place after a refusal and waits for a new Trust press", async () => {
			ids.serverIdNotices.mockResolvedValueOnce([]).mockResolvedValueOnce([notice]);
			answer.mockRejectedValueOnce({ code: "backend_scope_mismatch", message: "" });
			render(show([there]));
			await act(() => vi.advanceTimersByTimeAsync(600));
			await act(async () => press(button("agents.folderTrust.trust")));
			expect(errors.show).not.toHaveBeenCalled();
			expect(trust()).toBeNull();
			expect(card().textContent).toContain(t("agents.folderTrust.confirmServer", { server }));
			expect(confirm().getAttribute("data-variant")).toBe("default");
			press(confirm());
			expect(ids.confirmServerId).not.toHaveBeenCalled();
			await act(() => vi.advanceTimersByTimeAsync(600));
			await act(async () => press(confirm()));
			expect(ids.confirmServerId).toHaveBeenCalledWith(notice);
			expect(answer).toHaveBeenCalledTimes(1);
			press(button("agents.folderTrust.trust"));
			expect(answer).toHaveBeenCalledTimes(1);
			await act(() => vi.advanceTimersByTimeAsync(600));
			await act(async () => press(button("agents.folderTrust.trust")));
			expect(answer).toHaveBeenCalledTimes(2);
			expect(answer).toHaveBeenLastCalledWith(there, true, [there], false);
		});

		it("shows a pending ID before Trust and reads it again if it changed under the press", async () => {
			ids.serverIdNotices.mockResolvedValueOnce([notice]).mockResolvedValueOnce([
				{ ...notice, news: "account", said: { ids: { backend: "another" } } },
			]);
			ids.confirmServerId.mockRejectedValueOnce({ code: "server_id_not_as_shown", message: "Changed" });
			await act(async () => { render(show([there])); });
			await act(() => vi.advanceTimersByTimeAsync(600));
			expect(trust()).toBeNull();
			await act(async () => press(confirm()));
			expect(card().textContent).toContain(t("settings.backends.serverId.account"));
			expect(trust()).toBeNull();
			expect(answer).not.toHaveBeenCalled();
			expect(ids.confirmServerId).toHaveBeenCalledTimes(1);
		});

		it("never offers to confirm an ID two servers report and still lets the person decline", async () => {
			ids.serverIdNotices.mockResolvedValue([{ ...notice, sharedWith: "other" }]);
			await act(async () => { render(show([there])); });
			await act(() => vi.advanceTimersByTimeAsync(600));
			expect(trust()).toBeNull();
			expect(within(card()).getAllByRole("button")).toEqual([button("agents.folderTrust.dontTrust")]);
			await act(async () => press(button("agents.folderTrust.dontTrust")));
			expect(answer).toHaveBeenCalledWith(there, false, [there], false);
			expect(ids.confirmServerId).not.toHaveBeenCalled();
		});

		it("does not ask about a different server or a phone-only ID", async () => {
			ids.serverIdNotices.mockResolvedValue([
				{ ...notice, profileId: "other" },
				{ ...notice, said: { ids: { phones: "phone-id" } } },
			]);
			render(show([there]));
			await act(() => vi.advanceTimersByTimeAsync(600));
			expect(trust()).toBeTruthy();
			expect(ids.confirmServerId).not.toHaveBeenCalled();
		});

		it("says where to confirm a server whose ID isn't pinned, and keeps the question", async () => {
			answer.mockRejectedValueOnce({ code: "backend_scope_mismatch", message: "" });
			render(show([there]));
			await act(() => vi.advanceTimersByTimeAsync(600));
			await act(async () => press(button("agents.folderTrust.trust")));
			const page = t("settings.nav.servers");
			expect(errors.show).toHaveBeenCalledWith(
				t("settings.mobile.answers.serverId", { server, page }),
			);
			expect(button("agents.folderTrust.trust")).toBeTruthy();
		});

		it("asks before it replaces the app the server goes by, and holds again", async () => {
			answer.mockResolvedValueOnce({ kind: "other_app" });
			answer.mockResolvedValueOnce({ kind: "other_app" });
			render(show([there]));
			await act(() => vi.advanceTimersByTimeAsync(600));
			await act(async () => press(button("agents.folderTrust.trust")));
			expect(card().textContent).toContain(
				t("settings.mobile.answers.otherAppReplace", { server }),
			);
			await act(async () => press(button("agents.folderTrust.replace")));
			expect(answer).toHaveBeenCalledOnce();
			await act(() => vi.advanceTimersByTimeAsync(600));
			await act(async () => press(button("agents.folderTrust.replace")));
			expect(answer).toHaveBeenLastCalledWith(there, true, [there], true);
			await act(() => vi.advanceTimersByTimeAsync(600));
			await act(async () => press(button("common.cancel")));
			expect(button("agents.folderTrust.trust")).toBeTruthy();
			expect(answer).toHaveBeenCalledTimes(2);
		});

		it("asks anew after a replacement that failed", async () => {
			answer.mockResolvedValueOnce({ kind: "other_app" });
			answer.mockRejectedValueOnce({ code: "backend_transport_timeout", message: "timed out" });
			render(show([there]));
			for (const id of ["agents.folderTrust.trust", "agents.folderTrust.replace"]) {
				await act(() => vi.advanceTimersByTimeAsync(600));
				await act(async () => press(button(id)));
			}
			expect(answer).toHaveBeenCalledTimes(2);
			expect(button("agents.folderTrust.trust")).toBeTruthy();
		});
	});
});
