import { homeDir } from "@/lib/ipc";
import { readFile } from "@/lib/ipc/files";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";

/** The composer-queue probe's attachments scenario (#1198), on its own: a
 * screenshot pasted and a log dropped into the Work detail's composer of a
 * real Claude Code agent, then sent. The probe hands it the helpers it
 * shares with the other scenarios (`ComposerProbe`). */

/** What work-composer-queue-home-setup.mjs wrote for this scenario. */
export interface AttachmentsFixture {
	prompt: string;
	ready: string;
	text: string;
	log: string;
	answer: string;
}

type Step = (facts: object) => Promise<void>;

/** The composer-queue probe's helpers this scenario uses. */
export interface ComposerProbe {
	column(agentId: string): {
		conversation?: HTMLElement | null;
		composer?: HTMLFormElement | null;
		input?: HTMLTextAreaElement | null;
		transcript: string;
	};
	waitFor(
		message: string,
		ready: () => boolean,
		timeoutMs?: number,
		describe?: () => object,
	): Promise<void>;
	runtimeOf(agentId: string): HmuxAgentRuntimeState | undefined;
	working(agentId: string): boolean;
	describe(agentId: string): object;
	type(agentId: string, text: string, submit: "click" | "enter"): () => void;
	captureBoth(step: Step, phase: string, facts: () => object): Promise<void>;
}

function check(condition: unknown, message: string): asserts condition {
	if (!condition) throw new Error(message);
}

/** Keeps the person's own pasteboard out of the run: a paste here carries
 * its image in the event, and every clipboard command answers nothing while
 * the guard stands. Tauri's own `invoke` is read-only, so the guard sits
 * where its IPC leaves the page, on both routes Tauri takes: the `fetch` of
 * its custom protocol (`ipc://localhost/<command>`) and WebKit's message
 * handler its `postMessage` route posts to. The run goes on only once a
 * harmless command (`harmless`, one that always reaches the app) was seen
 * passing through the guard. */
const isClipboardCommand = (command: string) => command.includes("clipboard");

async function withoutPasteboard(
	harmless: () => Promise<unknown>,
): Promise<() => void> {
	const seen: string[] = [];
	const restores: Array<() => void> = [];
	const nothing = () =>
		new Response("null", {
			headers: { "Tauri-Response": "ok", "content-type": "application/json" },
		});
	const fetchCommand = window.fetch;
	window.fetch = (input, init) => {
		const url =
			typeof input === "string"
				? input
				: input instanceof URL
					? input.href
					: input.url;
		if (url.startsWith("ipc:")) {
			const command = decodeURIComponent(new URL(url).pathname.slice(1));
			seen.push(command);
			if (isClipboardCommand(command)) return Promise.resolve(nothing());
		}
		return fetchCommand(input, init);
	};
	restores.push(() => {
		window.fetch = fetchCommand;
	});
	const tauri = window as unknown as {
		webkit?: {
			messageHandlers?: { ipc?: { postMessage(data: unknown): void } };
		};
		__TAURI_INTERNALS__: { runCallback(id: number, data: unknown): void };
	};
	const handler = tauri.webkit?.messageHandlers?.ipc;
	if (handler) {
		const post = handler.postMessage;
		Object.defineProperty(handler, "postMessage", {
			configurable: true,
			writable: true,
			value(data: unknown) {
				let message: { cmd?: unknown; callback?: unknown } | undefined;
				try {
					message = typeof data === "string" ? JSON.parse(data) : undefined;
				} catch {
					message = undefined;
				}
				if (typeof message?.cmd === "string") {
					seen.push(message.cmd);
					if (isClipboardCommand(message.cmd)) {
						if (typeof message.callback === "number")
							tauri.__TAURI_INTERNALS__.runCallback(message.callback, null);
						return;
					}
				}
				post.call(handler, data);
			},
		});
		restores.push(() => {
			delete (handler as Partial<typeof handler>).postMessage;
		});
	}
	const restore = () => {
		for (const undo of restores.reverse()) undo();
	};
	// An uncached command: `homeDir` answers from memory after its first call.
	await harmless();
	if (seen.length === 0) {
		restore();
		throw new Error(
			"No command passed through the guard, so the pasteboard cannot be kept out of the run",
		);
	}
	return restore;
}

/** A small PNG, drawn here, standing for a screenshot. */
async function screenshotFile(): Promise<File> {
	const canvas = new OffscreenCanvas(320, 200);
	const context = canvas.getContext("2d");
	check(context, "No canvas to draw the screenshot");
	context.fillStyle = "#f4f4f5";
	context.fillRect(0, 0, 320, 200);
	context.fillStyle = "#ef4444";
	context.fillRect(16, 24, 180, 14);
	const blob = await canvas.convertToBlob({ type: "image/png" });
	return new File([blob], "image.png", { type: "image/png" });
}

/** An event that carries a DataTransfer, as WebKit hands one to the page. */
function carrying<E extends Event>(event: E, key: string, data: DataTransfer) {
	if (
		!(key in event) ||
		(event as unknown as Record<string, unknown>)[key] !== data
	)
		Object.defineProperty(event, key, { value: data });
	return event;
}

/** A screenshot pasted and a log dropped into the Work detail's composer of a
 * terminal agent at its idle prompt, then sent with a line of text: the
 * agent's next request carries both files' paths (#1198). */
export async function runAttachments(
	agentId: string,
	step: Step,
	fixture: AttachmentsFixture,
	probe: ComposerProbe,
) {
	const { column, waitFor, runtimeOf, working, describe, type, captureBoth } =
		probe;
	const idle = () =>
		!working(agentId) &&
		runtimeOf(agentId)?.attention === "none" &&
		column(agentId).transcript.includes(fixture.ready) &&
		Boolean(column(agentId).input);
	await waitFor(
		"The first turn did not end at the agent's prompt",
		idle,
		240_000,
		() => describe(agentId),
	);
	const chips = () =>
		[
			...(column(agentId).composer?.querySelectorAll(
				'[data-slot="attachment-chip"]',
			) ?? []),
		].map((chip) => ({
			name: chip.textContent ?? "",
			icon: chip.querySelector("svg")?.getAttribute("class") ?? "",
		}));
	const home = await homeDir();
	const restore = await withoutPasteboard(() =>
		readFile(`${home}/work-composer-queue-fixture.json`),
	);
	try {
		const input = column(agentId).input;
		check(input, "The Work detail has no composer");
		const pasted = new DataTransfer();
		pasted.items.add(await screenshotFile());
		input.dispatchEvent(
			carrying(
				new ClipboardEvent("paste", {
					bubbles: true,
					cancelable: true,
					clipboardData: pasted,
				}),
				"clipboardData",
				pasted,
			),
		);
		await waitFor(
			"The pasted screenshot did not attach",
			() => chips().length === 1,
			30_000,
			() => ({ chips: chips(), ...describe(agentId) }),
		);
		const dropped = new DataTransfer();
		dropped.items.add(
			new File([fixture.log], "build.log", { type: "text/plain" }),
		);
		input.dispatchEvent(
			carrying(
				new DragEvent("drop", {
					bubbles: true,
					cancelable: true,
					dataTransfer: dropped,
				}),
				"dataTransfer",
				dropped,
			),
		);
		await waitFor(
			"The dropped log did not attach",
			() => chips().length === 2,
			30_000,
			() => ({ chips: chips(), ...describe(agentId) }),
		);
	} finally {
		restore();
	}
	const submit = type(agentId, fixture.text, "click");
	await captureBoth(step, "attached", () => ({ chips: chips() }));
	submit();
	const message = () => {
		const conversation = column(agentId).conversation;
		const bubble = [...(conversation?.querySelectorAll("article") ?? [])].find(
			(article) => article.textContent?.includes(fixture.text),
		);
		return {
			images: [
				...(bubble?.querySelectorAll(
					'[data-slot="message-images"] [aria-label]',
				) ?? []),
			].map((image) => image.getAttribute("aria-label")),
			files:
				bubble?.querySelector('[data-slot="message-files"]')?.textContent ??
				null,
			referenceText: bubble?.textContent?.includes("Read the attached") ?? null,
			chipsLeft: chips().length,
			draft: column(agentId).input?.value ?? null,
			// The card's line that says what the agent was asked.
			card:
				document.querySelector(
					`[data-work-column="${CSS.escape(agentId)}"] header [data-slot="agent-row"]`,
				)?.textContent ?? null,
		};
	};
	await waitFor(
		"The message with its files was not taken up and answered",
		() =>
			idle() &&
			column(agentId).transcript.includes(fixture.answer) &&
			message().files !== null,
		240_000,
		() => ({ message: message(), ...describe(agentId) }),
	);
	await captureBoth(step, "sent", message);
	await step({ done: true });
}
