/** New uses the same persistent chat frame as every phone conversation. */
import { isShutdownProvider, providerShutdown } from "@/lib/agents/providerCatalog";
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
import { keptNote } from "@/lib/work/startOutcome";
import { currentLanguage, t } from "./i18n";
import type { FolderBrowserOutcome } from "./ipc";
import { awaitsStart, createStartFollower, startedSince } from "./newAgentFollow";
import { accountName, inherit, permissionLabel, type RunSetting, runChoices } from "./newAgentChoices";
import { cloudBlocked, cloudTrouble, draftCloud, mayBeThere } from "./newAgentCloud";
import { accountSheetNotes, placeSelectionPatch, projectAccountsStartBlock, reconcileDraftAccount } from "./newAgentProjectAccounts";
import { newAgentRefusal, type NewTrouble, startNotice, troubleDetails } from "./newAgentTrouble";
import {
	askStatus,
	changedRunSettings,
	currentLead,
	emptyNew,
	finished,
	freezeNew,
	keepNew,
	lastNewProvider,
	NEW_DRAFT_KEY,
	activeOffer,
	preselectProvider,
	readNew,
	recoverNew,
	rememberNewProvider,
	removed,
	type NewAnswer,
	type NewAttempt,
	type NewComputer,
	type NewDraft,
	type NewFailure,
	type NewInput,
	type NewOffer,
	type NewResult,
	type NewStatus,
} from "./newAgent";
import { drawParts, partsAround } from "./textParts";

export { opensOnNew } from "./newAgentFollow";

export interface NewAgentPorts {
	storage: Storage;
	computers(): readonly NewComputer[];
	refresh(failedStartHub?: string): Promise<void>;
	offer(
		hubId: string,
		input: {
			schemaVersion: 1;
			providerId?: string;
			executionProfile?: NewInput["executionProfile"];
		},
	): Promise<NewAnswer<NewOffer>>;
	start(hubId: string, input: NewInput): Promise<NewAnswer<NewResult>>;
	status: NewStatus;
	browse(hubId: string, path?: string): Promise<FolderBrowserOutcome>;
	createFolder(
		hubId: string,
		parent: string,
		name: string,
	): Promise<FolderBrowserOutcome>;
	opened(hubId: string, result: NewResult): Promise<void>;
	/** Shows the card that asks whether to trust the start's folder. */
	showQuestion(hubId: string, operationId: string): void;
	moveToLead(hubId: string, agentId: string, note: string, target: { name: string; label: string }): Promise<void>;
	close(): void;
	changed(): void;
	back?(action: () => void): () => void;
}

type Sheet = "place" | "run" | "computer" | RunSetting;
export function createNewAgentView(ports: NewAgentPorts) {
	let kept = emptyNew("");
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
	const trouble = () => (typeof notice === "object" ? notice : undefined);
	const follow = createStartFollower({
		status: ports.status,
		following: () =>
			!busy && feedback.isConnected && awaitsStart(trouble()) ? kept.attempt : undefined,
		said: (next) => {
			if (trouble()?.folderQuestion === next.folderQuestion) return;
			notice = next;
			redraw();
		},
		settled: () => void send(),
	});
	const letsGo = () => !!kept.attempt && (
		isShutdownProvider(kept.attempt.input.providerId) || mayBeThere(kept.attempt.result, failure ?? kept.attempt.refusal)
	);
	const canEditRefusal = () =>
		!letsGo() && (
			(kept.attempt?.uncertain === false && !!kept.attempt.refusal) ||
			kept.attempt?.result?.cloudRefused !== undefined
		);
	const computer = () =>
		ports.computers().find(({ id }) => id === kept.draft.hubId);
	const defaulted = <K extends keyof NewOffer["defaults"]>(key: K) =>
		kept.draft[key] ?? offer?.defaults[key];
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
	function accountLabel(profile = defaulted("executionProfile")): string {
		const account = offer?.accounts.find((each) => JSON.stringify(each.executionProfile) === JSON.stringify(profile));
		return account ? accountName(account) : profile?.kind === "credential_reference" ? profile.reference_id : profile ? t("new.providerDefault") : inherit();
	}
	const projectAccountsBlock = () => {
		const hub = computer();
		return !frozen() && !unreadable && hub?.reachable && hub.offered
			? projectAccountsStartBlock(kept.draft, offer, defaulted("providerId"), hub.label, placeLabel())
			: undefined;
	};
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
	const cloud = () => draftCloud(kept.draft, offer, defaulted("providerId"));
	/** The cloud this task goes to when possible. */
	const cloudFirst = () => {
		const name = cloud();
		return name && !kept.draft.here && !cloudBlocked(kept.draft, name)
			? t("new.cloud.ifPossible", { cloud: name })
			: undefined;
	};
	const reportsTo = () =>
		offer?.agents.find(
			({ agentId }) => agentId === kept.draft.parentClaim?.agentId,
		)?.name;
	/**
	 * One line naming only what differs from the computer's defaults, or that
	 * none does; an action when there is nothing to run on yet.
	 */
	function runLine(hub: NewComputer | undefined): {
		text: string[];
		action: boolean;
	} {
		if (!hub) return { text: [t("new.chooseComputer")], action: true };
		if (!offer) return { text: [hub.label], action: false };
		if (!defaulted("providerId"))
			return { text: [hub.label, t("new.chooseProvider")], action: true };
		const labels = {
			providerId: providerLabel,
			executionProfile: accountLabel,
			model: modelLabel,
			effort: () => defaulted("effort") ?? inherit(),
			permissionOverride: () =>
				permissionLabel(defaulted("permissionOverride"), offer, defaulted("providerId")),
		};
		const parent = reportsTo();
		const first = cloudFirst();
		const changed = [
			...(first ? [first] : []),
			...changedRunSettings(kept.draft, offer.defaults).map((key) =>
				labels[key](),
			),
			...(parent ? [t("new.reportsTo", { name: parent })] : []),
		];
		return {
			text: [
				hub.label,
				...(changed.length ? changed : [t("new.defaultSettings")]),
			],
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
		run.replaceChildren(
			...drawParts(line.text.flatMap((text, at) => [...(at ? [{ text: " · " }] : []), { text, whole: true as const }])),
		);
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
		const blockedByProjectAccounts = projectAccountsBlock();
		frame.send.disabled = locked || !kept.draft.note.trim() || !hub?.reachable || !hub.offered || loading || !defaulted("providerId") || blockedByProjectAccounts !== undefined;
		feedback.replaceChildren();
		const error = failure ?? kept.attempt?.refusal;
		const attemptProfile = kept.attempt?.input.executionProfile ?? defaulted("executionProfile");
		const said = trouble() ?? (notice === undefined && error ? newAgentRefusal(
			error, hub?.label ?? "", kept.attempt?.input.providerId ?? defaulted("providerId"), offer?.accounts,
			{ project: placeLabel(), account: attemptProfile ? accountLabel(attemptProfile) : t("new.providerDefault") },
		) : undefined);
		const text = said?.next ?? (typeof notice === "string" ? notice : undefined) ?? (busy ? t("new.checking") : !hub?.reachable ? t("new.offline") : !hub.offered ? t("new.updateBackend") : loading ? t("new.loading") : blockedByProjectAccounts);
		if (said?.said) feedback.append(element("p", undefined, said.said));
		const elsewhere = hub?.server && said?.folderQuestion ? hub.label : undefined;
		if (elsewhere) {
			const waits = element("p");
			waits.append(...drawParts(partsAround("new.folderWaitingServer", "server", elsewhere)));
			feedback.append(waits);
		} else if (text) feedback.append(element("p", undefined, text));
		if (said?.details)
			feedback.append(
				troubleDetails(said.details, detailsOpen, (open) => {
					detailsOpen = open;
				}),
			);
		const question = hub?.reachable && !elsewhere ? said?.folderQuestion : undefined;
		if (!busy && question) {
			feedback.append(
				button(t("new.showQuestion"), () =>
					ports.showQuestion(kept.draft.hubId, question),
				),
			);
		} else if (!busy && (frozen() || !hub?.reachable) && !isShutdownProvider(kept.attempt?.input.providerId) &&
			kept.attempt?.result?.cloudRefused === undefined) {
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
		if (letsGo() && !busy) {
			feedback.append(
				button(t("new.cloud.newNote"), () => {
					const { hubId, place, placeLabel, note } = kept.draft;
					// Emptied only where the agent's conversation holds the words.
					const held = kept.attempt?.result && keptNote(kept.attempt.result);
					kept = emptyNew(hubId);
					failure = undefined;
					notice = undefined;
					edit({ place, placeLabel, note: held ? "" : note });
					redraw();
				}),
			);
		}
		if (canEditRefusal() && !busy) {
			feedback.append(
				button(t("new.changeSettings"), () => void editAfterRefusal()),
			);
		}
		frame.fitInput();
		if (awaitsStart(said)) follow();
	}
	/** Goes on with a kept start as the computer's answer says. */
	async function goOn({ hubId, input }: NewAttempt, result: NewResult): Promise<void> {
		if (finished(result)) {
			await ports.opened(hubId, result);
			ports.storage.removeItem(NEW_DRAFT_KEY);
			kept = emptyNew(hubId);
			failure = undefined;
			notice = undefined;
		} else {
			const ended = providerShutdown(input.providerId, currentLanguage());
			notice = ended ? { next: t("agents.startFailure.providerShutdown", ended) }
				: cloudTrouble(result) ?? startNotice(result.receipt, computer()?.label ?? "");
			// The first conversation on a computer has no watch yet.
			if (result.receipt && !awaitsStart(notice)) void ports.refresh(hubId);
		}
	}
	async function editAfterRefusal(): Promise<void> {
		const attempt = kept.attempt;
		if (!attempt || !canEditRefusal() || busy) return;
		busy = true;
		redraw();
		try {
			const answer = await askStatus(attempt, ports.status);
			if (
				"result" in answer &&
				(answer.result.receipt === null || removed(answer.result))
			) {
				kept = { version: 1, draft: kept.draft };
				failure = undefined;
				notice = undefined;
				save();
				sheet = "run";
			} else if ("result" in answer && answer.result.cloudRefused !== undefined) {
				const { idempotencyKey: insteadOf } = attempt.input;
				kept = { ...kept, draft: { ...kept.draft, here: true, insteadOf }, attempt: undefined };
				notice = undefined;
				save();
				sheet = "run";
			} else if ("result" in answer) {
				kept = { ...kept, attempt: { ...attempt, result: answer.result } };
				save();
				await goOn(attempt, answer.result);
			} else {
				notice = t("new.runBlocked");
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
				? activeOffer(cached.value)
				: cached
					? {
							...activeOffer(cached.value),
							accounts: [],
							permissions: [],
							commandApproval: undefined,
							cloudProjects: undefined,
							projectAccounts: undefined,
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
		let accountAdjusted = false;
		try {
			const answer = await ports.offer(kept.draft.hubId, {
				schemaVersion: 1,
				providerId: kept.draft.providerId,
				executionProfile: kept.draft.executionProfile,
			});
			if (mine !== generation) return;
			if ("result" in answer) {
				failure = undefined;
				offer = activeOffer(answer.result);
				kept = {
					...kept,
					offer: { hubId: kept.draft.hubId, selection, value: offer },
				};
				// Keep an explicit limit across provider changes. Falling back to
				// Inherit could pick up a saved bypass instead.
				const picked = kept.draft.permissionOverride;
				if (!frozen() && picked && offer.permissions.includes("require_approvals") && !offer.permissions.includes(picked))
					kept = { ...kept, draft: { ...kept.draft, permissionOverride: "require_approvals" } };
				preselected = preselectOnce(offer);
				const adjusted = !frozen() && !unreadable ? reconcileDraftAccount(kept.draft, offer) : undefined;
				if (adjusted) {
					kept = { ...kept, draft: { ...kept.draft, ...adjusted } };
					accountAdjusted = adjusted.executionProfile !== undefined;
				}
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
		// The preselected provider's or auto-picked account's own models and defaults.
		if (preselected || accountAdjusted) await loadOffer();
	}
	async function refresh(): Promise<void> {
		try {
			await ports.refresh();
			if (!awaitsStart(trouble())) notice = undefined;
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
		if (!recovering && (!kept.draft.note.trim() || !computer()?.offered || !computer()?.reachable || !defaulted("providerId") || projectAccountsBlock() !== undefined)) return;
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
						cloudFirst() ? true : undefined,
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
				notice = cloudTrouble(answer.result) ?? t("new.notStarted");
			} else {
				if (attempt.input.providerId)
					rememberNewProvider(
						ports.storage,
						attempt.hubId,
						attempt.input.providerId,
					);
				// Only the start itself says which account Dure chose, not a status read later.
				const accountNotice = answer.result.accountNotice ?? attempt.result?.accountNotice;
				const placeNotice = answer.result.placeNotice ?? attempt.result?.placeNotice;
				const result = { ...answer.result, accountNotice, placeNotice };
				kept = {
					...kept,
					attempt: { ...kept.attempt!, result, refusal: undefined },
				};
				if (!save()) return;
				await goOn(attempt, result);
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
			const picked = changed ? undefined : placeSelectionPatch(kept.draft, { kind: "folder", path }, undefined, offer);
			edit({
				hubId,
				place: { kind: "folder", path },
				...(changed
					? { providerId: undefined, executionProfile: undefined, autoAccount: undefined, model: undefined, effort: undefined, permissionOverride: undefined, parentClaim: undefined, here: undefined, insteadOf: undefined }
					: picked?.change),
			});
			folders = undefined;
			show(undefined);
			if (changed || picked?.reload) {
				if (changed) preselect = true;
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
		const hub = computer();
		if (!hub?.reachable) return;
		const target = currentLead(offer, kept.draft.place);
		if (!target || frozen() || busy) return;
		busy = true;
		paint();
		void ports
			.moveToLead(hub.id, target.agentId, kept.draft.note, { name: target.name, label: hub.label })
			.then(() => {
				ports.storage.removeItem(NEW_DRAFT_KEY);
				kept = { ...kept, draft: { ...kept.draft, note: "", insteadOf: undefined } };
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
		const choose = (label: string, action: () => void, description?: string) => {
			const row = button(label, action);
			if (description) {
				row.classList.add("new-agent__choice--two");
				row.append(element("span", "new-agent__value", description));
			}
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
				const picked = placeSelectionPatch(kept.draft, { kind: "no_project" }, undefined, offer);
				edit(picked.change);
				show(undefined);
				if (picked.reload) void loadOffer();
			});
			for (const project of offer?.projects ?? [])
				choose(project.name, () => {
					const picked = placeSelectionPatch(kept.draft, { kind: "project", projectId: project.projectId }, project.name, offer);
					edit(picked.change);
					show(undefined);
					if (picked.reload) void loadOffer();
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
				["computer", cloudFirst() ?? computer()?.label ?? t("new.chooseComputer")],
				["account", accountLabel()],
				["provider", providerLabel()],
				["model", modelLabel()],
				["effort", defaulted("effort") ?? inherit()],
				["permissions", permissionLabel(defaulted("permissionOverride"), offer, defaulted("providerId"))],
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
			const name = cloud();
			const blocked = name && cloudBlocked(kept.draft, name);
			for (const hub of ports.computers()) {
				if (name && hub.id === kept.draft.hubId) {
					choose(t("new.cloud.ifPossible", { cloud: name }), () => selected({ here: undefined }));
					const entry = panel.lastElementChild as HTMLButtonElement;
					entry.classList.add("new-agent__choice--two");
					entry.disabled ||= blocked !== undefined;
					entry.append(element("span", "new-agent__value", blocked ?? t("new.cloud.otherwise", { computer: hub.label })));
				}
				choose(hub.label, () => {
					// The computer it is on already: only the place can change.
					if (hub.id === kept.draft.hubId) return selected({ here: name ? true : undefined });
					preselect = true;
					selected(
						{
							hubId: hub.id,
							place: { kind: "no_project" },
							providerId: undefined,
							executionProfile: undefined,
							autoAccount: undefined,
							model: undefined,
							effort: undefined,
							permissionOverride: undefined,
							parentClaim: undefined,
							here: undefined,
							insteadOf: undefined,
						},
						true,
					);
				});
			}
		} else {
			for (const { label, change, reload, description } of runChoices(active, offer, defaulted("providerId"), kept.draft.place))
				choose(label, () => selected(change, reload), description);
			const notes = active === "account" ? accountSheetNotes(kept.draft, offer, defaulted("providerId"), computer()?.label ?? "", placeLabel()) : [];
			for (const note of notes) panel.append(element("p", "new-agent__note", note));
		}
		if (offer?.truncated)
			panel.append(element("p", "new-agent__truncated", t("new.truncated")));
		return host;
	}
	function open(initial?: {
		hubId: string;
		projectId?: string;
		projectName?: string;
	}): void {
		try {
			kept =
				readNew(ports.storage) ??
				emptyNew(initial?.hubId ?? ports.computers()[0]?.id ?? "", initial);
		} catch {
			unreadable = true;
			notice = t("new.storageFailed");
		}
		if (!frozen() && isShutdownProvider(kept.draft.providerId)) {
			kept.draft = {
				...kept.draft, providerId: undefined, executionProfile: undefined, model: undefined,
				effort: undefined, permissionOverride: undefined,
			};
		}
		preselect = true;
		frame.input.value = kept.draft.note;
		// Still in the tap that opened New: iOS raises the keyboard only for a
		// focus the person's own tap caused.
		if (!frozen() && !unreadable) frame.input.focus({ preventScroll: true });
		void refresh().then(async () => {
			const { attempt } = kept;
			if (!attempt) return;
			const started = await startedSince(attempt, ports.status);
			if (kept.attempt !== attempt) return;
			if (!started) return void send();
			ports.storage.removeItem(NEW_DRAFT_KEY);
			notice = undefined;
			open(initial);
			redraw();
		});
	}
	return {
		open,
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
