/** New uses the same persistent chat frame as every phone conversation. */
import "./newAgentView.css";
import { newActionId } from "./actionId";
import { renderAgentChatScreen } from "./agentChatView";
import { createChatFrame } from "./chatFrame";
import { element, glyph, sheetShell } from "./dom";
import iconChevronRight from "./assets/icon-chevron-right.svg";
import {
	createFolderBrowserFlow,
	type FolderBrowserScreen,
} from "./folderBrowserFlow";
import { folderName } from "./folderBrowser";
import { t } from "./i18n";
import type { FolderBrowserOutcome } from "./ipc";
import { newAgentTrouble, type NewTrouble } from "./newAgentTrouble";
import {
	changedRunSettings,
	currentLead,
	finished,
	freezeNew,
	keepNew,
	lastNewProvider,
	NEW_DRAFT_KEY,
	preselectProvider,
	readNew,
	recoverNew,
	rememberNewProvider,
	removed,
	type KeptNew,
	type NewAnswer,
	type NewAttempt,
	type NewDraft,
	type NewFailure,
	type NewInput,
	type NewOffer,
	type NewResult,
} from "./newAgent";

interface NewComputer {
	id: string;
	label: string;
	reachable: boolean;
	offered: boolean;
}
export interface NewAgentPorts {
	storage: Storage;
	computers(): readonly NewComputer[];
	refresh(): Promise<void>;
	offer(
		hubId: string,
		input: {
			schemaVersion: 1;
			providerId?: string;
			executionProfile?: NewInput["executionProfile"];
		},
	): Promise<NewAnswer<NewOffer>>;
	start(hubId: string, input: NewInput): Promise<NewAnswer<NewResult>>;
	status(
		hubId: string,
		input: { schemaVersion: 1; idempotencyKey: string; includeStart: true },
	): Promise<NewAnswer<NewResult>>;
	browse(hubId: string, path?: string): Promise<FolderBrowserOutcome>;
	createFolder(
		hubId: string,
		parent: string,
		name: string,
	): Promise<FolderBrowserOutcome>;
	opened(hubId: string, result: NewResult): Promise<void>;
	/** Opens Home at the card that asks whether to trust the start's folder. */
	answerOnHome(hubId: string, operationId: string): void;
	moveToLead(hubId: string, agentId: string, note: string): Promise<void>;
	close(): void;
	changed(): void;
	back?(action: () => void): () => void;
}

type Sheet =
	| "place"
	| "run"
	| "computer"
	| "provider"
	| "account"
	| "model"
	| "effort"
	| "permissions"
	| "reports";
/** How often New asks after a start that waits for the person's answer about
 * its folder, which they can give elsewhere: as often as Home reads. */
const FOLDER_READ_MS = 2_000;

export function createNewAgentView(ports: NewAgentPorts) {
	let kept: KeptNew = {
		version: 1,
		draft: { hubId: "", note: "", place: { kind: "no_project" } },
	};
	let offer: NewOffer | undefined;
	let sheet: Sheet | undefined;
	let folders: FolderBrowserScreen | undefined;
	let busy = false;
	let loading = false;
	let generation = 0;
	let failure: NewFailure | undefined;
	let notice: string | NewTrouble | undefined;
	let detailsOpen = false;
	let unreadable = false;
	let nameEditing = false;
	/** The provider is still to be preselected for this New on its computer. */
	let preselect = false;
	const to = element("button", "new-agent__to");
	to.type = "button";
	const named = element("div", "new-agent__named");
	const run = element("button", "new-agent__run");
	run.type = "button";
	const lead = element("button", "new-agent__lead");
	lead.type = "button";
	const feedback = element("div", "new-agent__feedback");
	feedback.setAttribute("role", "status");
	const address = element("div", "new-agent__address");
	address.append(to, named);
	// Who the note is to and how it runs are quiet lines over the field; the
	// field holds only the note and Send, as every conversation's does.
	const head = element("div", "new-agent__head");
	head.append(address, run);
	const frame = createChatFrame({
		className: "new-agent",
		top: element("div"),
		aboveComposer: [lead, feedback, head],
		refresh: () => void refresh(),
	});
	frame.input.placeholder = t("new.placeholder");
	frame.send.setAttribute("aria-label", t("new.send"));
	const frozen = () => !!kept.attempt;
	/** The question this start waits on, while New says so. */
	const folderQuestion = () =>
		typeof notice === "object" ? notice.folderQuestion : undefined;
	let folderRead: ReturnType<typeof setTimeout> | undefined;
	/** Goes on by itself once the question is answered, while New is shown. */
	function followFolder(): void {
		if (!folderQuestion()) return;
		folderRead ??= setTimeout(async () => {
			const attempt = kept.attempt;
			const waits = () => !busy && feedback.isConnected && !!folderQuestion();
			if (attempt && waits()) {
				const answer = await ports
					.status(attempt.hubId, {
						schemaVersion: 1,
						idempotencyKey: attempt.input.idempotencyKey,
						includeStart: true,
					})
					.catch(() => undefined);
				const receipt =
					answer && "result" in answer ? answer.result.receipt : undefined;
				const answered =
					receipt && !newAgentTrouble(receipt, "").folderQuestion;
				if (answered && waits() && kept.attempt === attempt) void send();
			}
			folderRead = undefined;
			if (feedback.isConnected) followFolder();
		}, FOLDER_READ_MS);
	}
	const canEditRefusal = () =>
		kept.attempt?.uncertain === false && !!kept.attempt.refusal;
	const computer = () =>
		ports.computers().find(({ id }) => id === kept.draft.hubId);
	const defaulted = <K extends keyof NewOffer["defaults"]>(key: K) =>
		kept.draft[key] ?? offer?.defaults[key];
	const inherit = () => t("new.inherited");
	const placeLabel = () => {
		const place = kept.draft.place;
		return place.kind === "no_project"
			? t("new.noProject")
			: place.kind === "folder"
				? folderName(place.path)
				: (offer?.projects.find(
						({ projectId }) => projectId === place.projectId,
					)?.name ??
					kept.draft.placeLabel ??
					t("new.project"));
	};
	function save(): boolean {
		try {
			keepNew(ports.storage, kept);
			return true;
		} catch {
			notice = t("new.storageFailed");
			return false;
		}
	}
	function edit(change: Partial<NewDraft>): void {
		if (frozen() || unreadable) return;
		kept = { ...kept, draft: { ...kept.draft, ...change } };
		failure = undefined;
		notice = undefined;
		save();
		paint();
	}
	function redraw(): void {
		paint();
		ports.changed();
	}
	function show(next: Sheet | undefined): void {
		sheet = next;
		frame.release();
		redraw();
	}
	const accountName = (account: NewOffer["accounts"][number]) =>
		account.executionProfile.kind === "provider_default"
			? t("new.providerDefault")
			: account.label;
	function accountLabel(): string {
		const profile = defaulted("executionProfile");
		const account = offer?.accounts.find(
			(account) =>
				JSON.stringify(account.executionProfile) === JSON.stringify(profile),
		);
		return account
			? accountName(account)
			: profile?.kind === "credential_reference"
				? profile.reference_id
				: profile
					? t("new.providerDefault")
					: inherit();
	}
	function permissionLabel(value: NewInput["permissionOverride"]): string {
		return value ? t(`new.permission.${value}`) : inherit();
	}
	const providerLabel = () =>
		offer?.providers.find(
			({ providerId }) => providerId === defaulted("providerId"),
		)?.label ??
		defaulted("providerId") ??
		inherit();
	const modelLabel = () =>
		offer?.models.find(({ id }) => id === defaulted("model"))?.label ??
		defaulted("model") ??
		inherit();
	const reportsTo = () =>
		offer?.agents.find(
			({ agentId }) => agentId === kept.draft.parentClaim?.agentId,
		)?.name;
	/**
	 * One line naming only what differs from the computer's defaults, or that
	 * none does; an action when there is nothing to run on yet.
	 */
	function runLine(hub: NewComputer | undefined): {
		text: string;
		action: boolean;
	} {
		if (!hub) return { text: t("new.chooseComputer"), action: true };
		if (!offer) return { text: hub.label, action: false };
		if (!defaulted("providerId"))
			return {
				text: `${hub.label} · ${t("new.chooseProvider")}`,
				action: true,
			};
		const labels = {
			providerId: providerLabel,
			executionProfile: accountLabel,
			model: modelLabel,
			effort: () => defaulted("effort") ?? inherit(),
			permissionOverride: () =>
				permissionLabel(defaulted("permissionOverride")),
		};
		const parent = reportsTo();
		const changed = [
			...changedRunSettings(kept.draft, offer.defaults).map((key) =>
				labels[key](),
			),
			...(parent ? [t("new.reportsTo", { name: parent })] : []),
		];
		return {
			text: [
				hub.label,
				...(changed.length ? changed : [t("new.defaultSettings")]),
			].join(" · "),
			action: false,
		};
	}
	/** Once per opened New or changed computer: the provider it starts with. */
	function preselectOnce(next: NewOffer): boolean {
		if (!preselect || frozen() || unreadable) return false;
		preselect = false;
		if (kept.draft.providerId) return false;
		const providerId = preselectProvider(
			next,
			lastNewProvider(ports.storage, kept.draft.hubId),
		);
		if (!providerId || providerId === next.defaults.providerId) return false;
		kept = { ...kept, draft: { ...kept.draft, providerId } };
		return true;
	}
	function paint(): void {
		frame.input.placeholder = t("new.placeholder");
		frame.send.setAttribute("aria-label", t("new.send"));
		const hub = computer();
		const locked = busy || frozen() || unreadable;
		to.textContent = t("new.to", { place: placeLabel() });
		to.disabled = locked;
		if (!nameEditing) {
			const name = kept.draft.name ?? "";
			const button = element(
				"button",
				"new-agent__name",
				name ? t("new.named", { name }) : t("new.nameAction"),
			);
			button.type = "button";
			button.disabled = locked;
			button.onclick = () => {
				nameEditing = true;
				const field = element("input", "new-agent__name-input");
				field.value = name;
				field.setAttribute("aria-label", t("new.name"));
				field.oninput = () => edit({ name: field.value || undefined });
				field.onblur = () => {
					nameEditing = false;
					paint();
				};
				named.replaceChildren(field);
				field.focus();
			};
			named.replaceChildren(button);
		}
		const line = runLine(hub);
		run.textContent = line.text;
		run.classList.toggle("new-agent__run--action", line.action);
		run.hidden = !!hub?.reachable && !hub.offered;
		const target =
			hub?.reachable && hub.offered
				? currentLead(offer, kept.draft.place)
				: undefined;
		lead.hidden = !target;
		lead.disabled = locked;
		lead.textContent = target
			? t("new.lead", { name: target.name, place: placeLabel() })
			: "";
		frame.input.readOnly = locked;
		if (frame.input.value !== kept.draft.note)
			frame.input.value = kept.draft.note;
		frame.send.disabled =
			locked ||
			!kept.draft.note.trim() ||
			!hub?.reachable ||
			!hub.offered ||
			loading ||
			!defaulted("providerId");
		feedback.replaceChildren();
		const trouble = typeof notice === "object" ? notice : undefined;
		const text =
			trouble?.next ??
			(typeof notice === "string" ? notice : undefined) ??
			failure?.message ??
			kept.attempt?.refusal?.message ??
			(busy
				? t("new.checking")
				: !hub?.reachable
					? t("new.offline")
					: !hub.offered
						? t("new.updateBackend")
						: loading
							? t("new.loading")
							: undefined);
		if (trouble?.said) feedback.append(element("p", undefined, trouble.said));
		if (text) feedback.append(element("p", undefined, text));
		if (trouble?.details) {
			const details = element("details", "new-agent__details");
			const summary = element("summary", undefined, t("new.errorDetails"));
			summary.append(
				" ",
				glyph(iconChevronRight, 12, "new-agent__details-chevron"),
			);
			details.append(
				summary,
				element("pre", undefined, trouble.details),
			);
			details.open = detailsOpen;
			details.addEventListener("toggle", () => {
				detailsOpen = details.open;
			});
			feedback.append(details);
		}
		const question = hub?.reachable ? folderQuestion() : undefined;
		if (!busy && question) {
			feedback.append(
				button(t("new.answerOnHome"), () =>
					ports.answerOnHome(kept.draft.hubId, question),
				),
			);
		} else if (!busy && (frozen() || !hub?.reachable)) {
			feedback.append(
				button(
					t(frozen() ? "new.checkAgain" : "new.reconnect"),
					() => void (frozen() ? send() : refresh()),
				),
			);
		}
		if (failure && !frozen() && !busy && hub?.reachable) {
			feedback.append(button(t("new.checkAgain"), () => void refresh()));
		}
		if (canEditRefusal() && !busy) {
			feedback.append(
				button(t("new.changeSettings"), () => void editAfterRefusal()),
			);
		}
		frame.fitInput();
		followFolder();
	}
	async function editAfterRefusal(): Promise<void> {
		const attempt = kept.attempt;
		if (!attempt || !canEditRefusal() || busy) return;
		busy = true;
		redraw();
		try {
			const answer = await ports.status(attempt.hubId, {
				schemaVersion: 1,
				idempotencyKey: attempt.input.idempotencyKey,
				includeStart: true,
			});
			if (
				"result" in answer &&
				(answer.result.receipt === null || removed(answer.result))
			) {
				kept = { version: 1, draft: kept.draft };
				failure = undefined;
				notice = undefined;
				save();
				sheet = "run";
			} else {
				if ("result" in answer) {
					kept = { ...kept, attempt: { ...attempt, result: answer.result } };
					save();
				}
				notice =
					"result" in answer && answer.result.receipt
						? newAgentTrouble(answer.result.receipt, computer()?.label ?? "")
						: t("new.runBlocked");
			}
		} catch {
			notice = t("new.unknown");
		} finally {
			busy = false;
			redraw();
		}
	}
	function button(label: string, action: () => void): HTMLButtonElement {
		const node = element("button", "new-agent__choice", label);
		node.type = "button";
		node.onclick = action;
		return node;
	}
	async function loadOffer(): Promise<void> {
		const mine = ++generation;
		const selection = JSON.stringify([
			kept.draft.providerId,
			kept.draft.executionProfile,
		]);
		const cached =
			kept.offer?.hubId === kept.draft.hubId ? kept.offer : undefined;
		offer =
			cached?.selection === selection
				? cached.value
				: cached
					? {
							...cached.value,
							accounts: [],
							models: [],
							efforts: [],
							defaults: {},
						}
					: undefined;
		if (!computer()?.reachable || !computer()?.offered) {
			if (computer()?.reachable) offer = undefined;
			loading = false;
			redraw();
			return;
		}
		loading = true;
		redraw();
		let preselected = false;
		try {
			const answer = await ports.offer(kept.draft.hubId, {
				schemaVersion: 1,
				providerId: kept.draft.providerId,
				executionProfile: kept.draft.executionProfile,
			});
			if (mine !== generation) return;
			if ("result" in answer) {
				failure = undefined;
				offer = answer.result;
				kept = {
					...kept,
					offer: { hubId: kept.draft.hubId, selection, value: offer },
				};
				preselected = preselectOnce(offer);
				save();
			} else failure = answer.error;
		} catch {
			if (mine === generation) notice = t("new.offline");
		} finally {
			if (mine === generation) {
				loading = false;
				redraw();
			}
		}
		// The preselected provider's own accounts, models and defaults.
		if (preselected) await loadOffer();
	}
	async function refresh(): Promise<void> {
		try {
			await ports.refresh();
			if (!folderQuestion()) notice = undefined;
		} catch {
			notice = t("new.offline");
		}
		await loadOffer();
	}
	async function startAttempt(
		attempt: NewAttempt,
	): Promise<NewAnswer<NewResult>> {
		// Older saved attempts without this field may already be in flight.
		const earlierUncertainty = attempt.uncertain !== false;
		kept = {
			...kept,
			attempt: { ...attempt, uncertain: true, refusal: undefined },
		};
		// A crash or lost response from here onward must retain the same request.
		if (!save()) throw new Error("new.storageFailed");
		const answer = await ports.start(attempt.hubId, attempt.input);
		if (
			"error" in answer &&
			answer.error.disposition === "terminal" &&
			!earlierUncertainty
		) {
			kept = {
				...kept,
				attempt: { ...attempt, uncertain: false, refusal: answer.error },
			};
			save();
		}
		return answer;
	}
	async function send(): Promise<void> {
		if (busy || unreadable) return;
		const recovering = !!kept.attempt;
		if (computer()?.reachable && !computer()?.offered) {
			notice = t("new.updateBackend");
			redraw();
			return;
		}
		if (
			!recovering &&
			(!kept.draft.note.trim() ||
				!computer()?.offered ||
				!computer()?.reachable ||
				!defaulted("providerId"))
		)
			return;
		notice = undefined;
		failure = undefined;
		try {
			if (!kept.attempt) {
				detailsOpen = false;
				kept = {
					...kept,
					attempt: freezeNew(
						{ ...kept.draft, providerId: defaulted("providerId") },
						newActionId(),
					),
				};
			}
			if (!save()) {
				redraw();
				return;
			}
			const attempt = kept.attempt;
			if (!attempt) return;
			busy = true;
			redraw();
			const answer = recovering
				? await recoverNew(attempt, {
						status: ports.status,
						start: () => startAttempt(attempt),
					})
				: await startAttempt(attempt);
			if ("error" in answer) failure = answer.error;
			else if (removed(answer.result)) {
				kept = { version: 1, draft: kept.draft };
				save();
				notice = t("new.notStarted");
			} else {
				if (attempt.input.providerId)
					rememberNewProvider(
						ports.storage,
						attempt.hubId,
						attempt.input.providerId,
					);
				kept = {
					...kept,
					attempt: {
						...kept.attempt!,
						result: answer.result,
						refusal: undefined,
					},
				};
				if (!save()) return;
				if (finished(answer.result)) {
					await ports.opened(attempt.hubId, answer.result);
					ports.storage.removeItem(NEW_DRAFT_KEY);
					kept = {
						version: 1,
						draft: {
							hubId: attempt.hubId,
							note: "",
							place: { kind: "no_project" },
						},
					};
				} else {
					const receipt = answer.result.receipt;
					notice =
						receipt && !["applying", "ready_to_succeed"].includes(receipt.state)
							? newAgentTrouble(receipt, computer()?.label ?? "")
							: t("new.pending");
				}
			}
		} catch (error) {
			notice =
				error instanceof Error &&
				["new.tooLarge", "new.storageFailed"].includes(error.message)
					? t(error.message)
					: t("new.unknown");
		} finally {
			busy = false;
			redraw();
		}
	}
	const browser = createFolderBrowserFlow({
		back: ports.back,
		browse: ports.browse,
		create: ports.createFolder,
		close: () => {
			folders = undefined;
			show("place");
		},
		choose: (hubId, path) => {
			const changed = hubId !== kept.draft.hubId;
			edit({
				hubId,
				place: { kind: "folder", path },
				...(changed
					? {
							providerId: undefined,
							executionProfile: undefined,
							model: undefined,
							effort: undefined,
							permissionOverride: undefined,
							parentClaim: undefined,
						}
					: {}),
			});
			folders = undefined;
			show(undefined);
			if (changed) {
				preselect = true;
				void loadOffer();
			}
		},
		show: (next) => {
			folders = next;
			ports.changed();
		},
		remember: (next) => {
			folders = next;
		},
		current: () => folders,
		describeError: () => t("폴더를 열지 못했습니다"),
	});
	to.onclick = () => show("place");
	run.onclick = () => show("run");
	frame.input.oninput = () => edit({ note: frame.input.value });
	frame.send.onclick = () => void send();
	lead.onclick = () => {
		const target = computer()?.reachable
			? currentLead(offer, kept.draft.place)
			: undefined;
		if (!target || frozen() || busy) return;
		busy = true;
		paint();
		void ports
			.moveToLead(kept.draft.hubId, target.agentId, kept.draft.note)
			.then(() => {
				ports.storage.removeItem(NEW_DRAFT_KEY);
				kept = { ...kept, draft: { ...kept.draft, note: "" } };
			})
			.catch(() => {
				notice = t("new.moveFailed");
			})
			.finally(() => {
				busy = false;
				redraw();
			});
	};
	function renderSheet(): HTMLElement | undefined {
		if (!sheet) return undefined;
		const active = sheet;
		const dismiss =
			ports.back?.(() =>
				show(active === "run" || active === "place" ? undefined : "run"),
			) ?? (() => show(undefined));
		const { host, panel } = sheetShell(
			t(`new.${active}`),
			dismiss,
			"new-agent-sheet",
		);
		panel.setAttribute("role", "dialog");
		panel.setAttribute("aria-label", t(`new.${active}`));
		const choose = (label: string, action: () => void) => {
			const row = button(label, action);
			row.disabled = frozen() || busy || unreadable;
			panel.append(row);
		};
		const selected = (change: Partial<NewDraft>, reload = false) => {
			edit(change);
			show("run");
			if (reload) void loadOffer();
		};
		if (
			["account", "model", "effort"].includes(active) &&
			!defaulted("providerId")
		) {
			choose(t("new.chooseProvider"), () => show("provider"));
		}
		if (active === "place") {
			choose(t("new.noProject"), () => {
				edit({ place: { kind: "no_project" } });
				show(undefined);
			});
			for (const project of offer?.projects ?? [])
				choose(project.name, () => {
					edit({
						place: { kind: "project", projectId: project.projectId },
						placeLabel: project.name,
					});
					show(undefined);
				});
			choose(t("new.chooseFolder"), () => {
				sheet = undefined;
				browser.open(
					{ hubId: kept.draft.hubId, boxLabel: computer()?.label ?? "" },
					ports.computers().map(({ id, label }) => ({ id, label })),
				);
			});
		} else if (active === "run") {
			const rows: [Sheet, string][] = [
				["computer", computer()?.label ?? t("new.chooseComputer")],
				["account", accountLabel()],
				["provider", providerLabel()],
				["model", modelLabel()],
				["effort", defaulted("effort") ?? inherit()],
				["permissions", permissionLabel(defaulted("permissionOverride"))],
				["reports", reportsTo() ?? t("new.nobody")],
			];
			for (const [key, value] of rows) {
				const row = button("", () => show(key));
				const change = element("span", "new-agent__change");
				change.append(
					element("span", "new-agent__value", value),
					glyph(iconChevronRight, 16),
				);
				row.append(element("span", undefined, t(`new.${key}`)), change);
				row.disabled = frozen() || busy;
				panel.append(row);
			}
		} else if (active === "computer") {
			for (const hub of ports.computers())
				choose(hub.label, () => {
					preselect = true;
					selected(
						{
							hubId: hub.id,
							place: { kind: "no_project" },
							providerId: undefined,
							executionProfile: undefined,
							model: undefined,
							effort: undefined,
							permissionOverride: undefined,
							parentClaim: undefined,
						},
						true,
					);
				});
		} else if (active === "provider") {
			if (offer?.defaults.providerId)
				choose(inherit(), () =>
					selected(
						{
							providerId: undefined,
							executionProfile: undefined,
							model: undefined,
							effort: undefined,
						},
						true,
					),
				);
			for (const provider of offer?.providers ?? [])
				choose(provider.label, () =>
					selected(
						{
							providerId: provider.providerId,
							executionProfile: undefined,
							model: undefined,
							effort: undefined,
						},
						true,
					),
				);
		} else if (active === "account") {
			choose(inherit(), () => selected({ executionProfile: undefined }, true));
			for (const account of offer?.accounts ?? [])
				choose(
					[
						accountName(account),
						account.usage,
						account.availability && account.availability !== "unknown"
							? t(`new.account.${account.availability}`)
							: undefined,
					]
						.filter(Boolean)
						.join(" · "),
					() => selected({ executionProfile: account.executionProfile }, true),
				);
		} else if (active === "model") {
			choose(inherit(), () => selected({ model: undefined }));
			for (const model of offer?.models ?? [])
				choose(model.label, () => selected({ model: model.id }));
		} else if (active === "effort") {
			choose(inherit(), () => selected({ effort: undefined }));
			for (const effort of offer?.efforts ?? [])
				choose(effort, () => selected({ effort }));
		} else if (active === "permissions") {
			choose(inherit(), () => selected({ permissionOverride: undefined }));
			for (const permission of offer?.permissions ?? [])
				choose(permissionLabel(permission), () =>
					selected({ permissionOverride: permission }),
				);
		} else {
			choose(t("new.nobody"), () => selected({ parentClaim: undefined }));
			for (const agent of offer?.agents.filter(({ current }) => current) ?? [])
				choose(agent.name, () =>
					selected({ parentClaim: { agentId: agent.agentId } }),
				);
		}
		if (offer?.truncated)
			panel.append(element("p", "new-agent__truncated", t("new.truncated")));
		return host;
	}
	return {
		open(initial?: {
			hubId: string;
			projectId?: string;
			projectName?: string;
		}): void {
			try {
				const saved = readNew(ports.storage);
				if (saved) kept = saved;
				else
					kept = {
						version: 1,
						draft: {
							hubId: initial?.hubId ?? ports.computers()[0]?.id ?? "",
							placeLabel: initial?.projectName,
							note: "",
							place: initial?.projectId
								? { kind: "project", projectId: initial.projectId }
								: { kind: "no_project" },
						},
					};
			} catch {
				unreadable = true;
				notice = t("new.storageFailed");
			}
			preselect = true;
			frame.input.value = kept.draft.note;
			// Still in the tap that opened New: iOS raises the keyboard only for a
			// focus the person's own tap caused.
			if (!frozen() && !unreadable) frame.input.focus({ preventScroll: true });
			void refresh().then(() => {
				if (kept.attempt) void send();
			});
		},
		render(): HTMLElement {
			if (folders) return browser.render(folders);
			paint();
			const screen = renderAgentChatScreen(
				{ title: t("new.title"), machine: "" },
				{
					back: ports.back?.(ports.close) ?? ports.close,
					chat: (container) => frame.mount(container),
				},
			);
			const overlay = renderSheet();
			if (overlay) screen.append(overlay);
			return screen;
		},
		release: () => frame.release(),
	};
}
