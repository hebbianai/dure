// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { WorkTeammateQuestion } from "@/components/work/WorkTeammateQuestion";
import { t } from "@/lib/i18n";
import * as backend from "@/lib/ipc/dureBackend";
import type { TeamOutcome } from "@/lib/team/teamModel";
import { letItStand } from "@/test/letItStand";

afterEach(cleanup);

const button = (name: string) => screen.getByRole("button", { name });
const send = () => button(t("work.teammate.send", { name: "Kai" }));
const ask = () => button(t("work.teammate.ask", { agent: "Pine" }));
const taken = async (): Promise<TeamOutcome> => ({ taken: true });
const question = () => ({
	agentName: "Pine", teammate: "Kai", question: "Which **file**?\n\u202e[link](https://example.org)", asked: false,
	onAsk: vi.fn(taken), onSend: vi.fn(taken), onDismiss: vi.fn(),
});

it("warns about an email on the editable line without counting the agent attribution", async () => {
	const props = question();
	const answer = "Next step\nTry sky+test@bird.dev";
	const request = vi.fn().mockRejectedValue(new backend.DureBackendRequestError(
		"cloud_task_private", "Not for display", { kind: "operation", disposition: "terminal" },
		{ findings: [{ kind: "email", line: 2 }] },
	));
	const create = vi.spyOn(backend, "createDureBackendRequester").mockReturnValue(request);
	try {
		render(<WorkTeammateQuestion {...props} asked answer={answer} />);
		await letItStand();
		expect(screen.getByRole("status").textContent).toBe(t("work.place.why.email", { line: 2 }));
		expect(create).toHaveBeenCalledWith(expect.objectContaining({ profileId: "local" }));
		expect(request).toHaveBeenCalledExactlyOnceWith("agent_spawn.choose_place", {
			schemaVersion: 1, idempotencyKey: "work-teammate-answer", providerId: "work",
			executionProfile: { kind: "provider_default" }, accountFixed: false,
			note: answer, checkOnly: true, onlyIfChosen: false, place: { kind: "no_project" },
		});
		await letItStand();
		expect(props.onSend).not.toHaveBeenCalled();
		await act(async () => fireEvent.click(send()));
		expect(props.onSend).toHaveBeenCalledExactlyOnceWith(`${t("work.teammate.source", { agent: "Pine" })}\n${answer}`);
	} finally {
		create.mockRestore();
	}
});

it("checks only the current draft and never replays a press made during a check", async () => {
	vi.useFakeTimers();
	const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
	const props = question();
	let refuse!: (error: unknown) => void;
	const request = vi.fn()
		.mockReturnValueOnce(new Promise((_, reject) => { refuse = reject; }))
		.mockRejectedValueOnce(new backend.DureBackendRequestError("backend_transport_capability_missing",
			"Older host", { kind: "transport" }, { capability: "agent_spawn.cloud_task_private.v1" }));
	const create = vi.spyOn(backend, "createDureBackendRequester").mockReturnValue(request);
	try {
		render(<WorkTeammateQuestion {...props} />);
		await pass(550);
		expect(request).not.toHaveBeenCalled();
		fireEvent.click(button(t("work.teammate.myself")));
		const field = screen.getByRole("textbox");
		fireEvent.change(field, { target: { value: "Connect to windmill.lan" } });
		await pass(550);
		expect(send()).toHaveProperty("disabled", true);
		fireEvent.click(send());
		fireEvent.change(field, { target: { value: "Changed" } });
		fireEvent.change(field, { target: { value: "Check ~/.env" } });
		await pass(550);
		expect(request).toHaveBeenCalledTimes(2);
		await act(async () => refuse(new backend.DureBackendRequestError(
			"cloud_task_private", "Not for display", { kind: "operation", disposition: "terminal" },
			{ findings: [{ kind: "private_host", line: 1 }] },
		)));
		expect(screen.getByRole("status").textContent).toBe(t("work.teammate.path", { line: 1 }));
		expect(props.onSend).not.toHaveBeenCalled();
		await act(async () => fireEvent.click(send()));
		expect(props.onSend).toHaveBeenCalledExactlyOnceWith("Check ~/.env");
	} finally {
		create.mockRestore();
		vi.useRealTimers();
	}
});

it("waits for a fresh check after undoing an edit to an answer that timed out", async () => {
	vi.useFakeTimers();
	const pass = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
	const props = question();
	const answer = "Try sky+test@bird.dev";
	let refuse!: (error: unknown) => void;
	const pending = new Promise(() => {});
	const request = vi.fn()
		.mockReturnValueOnce(pending)
		.mockReturnValueOnce(pending)
		.mockReturnValueOnce(new Promise((_, reject) => { refuse = reject; }));
	const create = vi.spyOn(backend, "createDureBackendRequester").mockReturnValue(request);
	try {
		render(<WorkTeammateQuestion {...props} asked answer={answer} />);
		await pass(2_100);
		expect(send()).toHaveProperty("disabled", false);
		const field = screen.getByRole("textbox");
		fireEvent.change(field, { target: { value: "Changed" } });
		await pass(200);
		fireEvent.change(field, { target: { value: answer } });
		await pass(550);
		expect(request).toHaveBeenCalledTimes(3);
		expect(send()).toHaveProperty("disabled", true);
		fireEvent.click(send());
		await act(async () => refuse(new backend.DureBackendRequestError(
			"cloud_task_private", "Not for display", { kind: "operation", disposition: "terminal" },
			{ findings: [{ kind: "email", line: 1 }] },
		)));
		expect(screen.getByRole("status").textContent).toBe(t("work.place.why.email", { line: 1 }));
		await pass(550);
		expect(props.onSend).not.toHaveBeenCalled();
		await act(async () => fireEvent.click(send()));
		expect(props.onSend).toHaveBeenCalledExactlyOnceWith(`${t("work.teammate.source", { agent: "Pine" })}\n${answer}`);
	} finally {
		create.mockRestore();
		vi.useRealTimers();
	}
});

it("relays only the full plain preview, once the owner has seen and pressed Ask", async () => {
	const props = question();
	const { container } = render(<WorkTeammateQuestion {...props} />);
	const preview = `${container.querySelector("p")?.textContent}\n\n${container.querySelector("blockquote")?.textContent?.replace(/^/gm, "> ")}`;
	expect(preview).toBe(`${t("work.teammate.prompt")}\n\n> ${t("work.teammate.from", { name: "Kai" })}\n> Which **file**?\n> \\u202e[link](https://example.org)`);
	expect(screen.queryByRole("link")).toBeNull();
	fireEvent.click(ask());
	await letItStand();
	expect(props.onAsk).not.toHaveBeenCalled();
	await act(async () => {
		fireEvent.click(ask());
		fireEvent.click(ask());
	});
	expect(props.onAsk).toHaveBeenCalledExactlyOnceWith(preview);
	expect(props.onSend).not.toHaveBeenCalled();
});

it("leaves the answer with the owner for review and sends their edit with its source", async () => {
	const props = { ...question(), asked: true };
	const { rerender } = render(<WorkTeammateQuestion {...props} />);
	expect(screen.getByRole("status").textContent).toBe(t("work.teammate.wait", { agent: "Pine" }));
	rerender(<WorkTeammateQuestion {...props} answer="password=example" />);
	const field = screen.getByRole("textbox");
	expect(field).toHaveProperty("value", "password=example");
	const source = t("work.teammate.source", { agent: "Pine" });
	expect(screen.getByText(source)).toBeTruthy();
	expect(screen.getByRole("status").textContent).toBe(t("work.teammate.credential", { line: 1 }));
	fireEvent.change(field, { target: { value: "See notes.txt\u200b" } });
	expect(screen.queryByRole("status")).toBeNull();
	await letItStand();
	expect(props.onSend).not.toHaveBeenCalled();
	await act(async () => fireEvent.click(send()));
	expect(props.onSend).toHaveBeenCalledExactlyOnceWith(`${source}\nSee notes.txt\\u200b`);
});

it("keeps a personal draft through a late answer and a refusal without attributing it to the agent", async () => {
	const props = { ...question(), asked: true };
	props.onSend.mockResolvedValue({ taken: false, notice: { reason: "denied" } });
	const { rerender } = render(<WorkTeammateQuestion {...props} />);
	await letItStand();
	fireEvent.click(button(t("work.teammate.myself")));
	expect(send()).toHaveProperty("disabled", true);
	fireEvent.change(screen.getByRole("textbox"), { target: { value: "My answer" } });
	rerender(<WorkTeammateQuestion {...props} answer="Late answer" />);
	await letItStand();
	await act(async () => fireEvent.click(send()));
	expect(props.onSend).toHaveBeenCalledExactlyOnceWith("My answer");
	expect(screen.getByRole("textbox")).toHaveProperty("value", "My answer");
	expect(screen.getByRole("status").textContent).toBe(t("team.notice.denied"));
	expect(props.onAsk).not.toHaveBeenCalled();
});

it("dismisses without contacting either party", async () => {
	const props = question();
	render(<WorkTeammateQuestion {...props} />);
	await letItStand();
	fireEvent.click(button(t("work.teammate.dismiss")));
	expect(props.onDismiss).toHaveBeenCalledOnce();
	expect(props.onAsk).not.toHaveBeenCalled();
	expect(props.onSend).not.toHaveBeenCalled();
});

it("requires the owner to choose an agent post explicitly and never sends on selection", () => {
	const props = { ...question(), asked: true };
	const post = { id: "p", clientId: "note", author: "agent", conversation: "dm", seq: 2,
		body: "A note", mentions: [], createdAtMs: 1, replies: 0 };
	render(<WorkTeammateQuestion {...props} posts={[post]} />);
	expect(screen.queryByRole("textbox")).toBeNull();
	fireEvent.click(button(t("work.teammate.choose", { agent: "Pine" })));
	expect(screen.getByRole("textbox")).toHaveProperty("value", "A note");
	expect(props.onSend).not.toHaveBeenCalled();
});

it("reserves a pending decision for the owner and flags a turn covering other messages", () => {
	const props = question();
	const { rerender } = render(<WorkTeammateQuestion {...props} blocked />);
	expect(ask()).toHaveProperty("disabled", true);
	expect(button(t("work.teammate.myself"))).toHaveProperty("disabled", false);
	rerender(<WorkTeammateQuestion {...props} asked answer="Together" combined />);
	expect(screen.getByText(t("work.teammate.combined"))).toBeTruthy();
});
