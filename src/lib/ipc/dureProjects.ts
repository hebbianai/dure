import { pathKey } from "@/lib/files/paths";
import { t } from "@/lib/i18n";
import { createDureBackendRequester, type DureBackendRequester, dureBackendCapabilityMissing } from "@/lib/ipc/dureBackend";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { isDureSlugV1 } from "../../../cli/lib/contracts/protocol-identity.mjs";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { asRecord, nonNegativeInteger, positiveInteger } from "@/lib/payloadGuards";
import { backendProfileDeclares, type DureBackendProfileSummary } from "@/lib/ipc/dureBackendProfiles";

export interface DureProjectOption {
	id: string;
	displayName: string;
}

export async function readDureProjects(
	request: DureBackendRequester,
	authority: DureBackendRouteAuthorityV1,
	invalid: () => never,
): Promise<{ projects: DureProjectOption[]; complete: boolean }> {
	const { result } = await request(
		"projects.list",
		{ schemaVersion: 1, maxItems: 128 },
		{ kind: "exact", authority },
	);
	if (!Array.isArray(result.projects) || typeof result.complete !== "boolean")
		invalid();
	const projects = result.projects.map((value) => {
		const project = asRecord(value);
		if (
			!project ||
			typeof project.id !== "string" ||
			!project.id ||
			typeof project.displayName !== "string"
		)
			invalid();
		return { id: project.id, displayName: project.displayName };
	});
	return { projects, complete: result.complete };
}

interface ReaderTarget {
	projectId: string;
	authority: DureBackendRouteAuthorityV1;
}

export interface ProjectReader extends ReaderTarget {
	readerId: string | null;
	reader: string | null;
	ended: boolean;
	paths: string[];
	unavailable?: string;
	question?: { number: number; sinceMs: number; waiting: number };
}

function invalidReader(): never {
	throw new Error(t("ipc.dureRun.invalidResponse"));
}

/** The reader belongs to a folder of this computer. */
const localRequest = (): DureBackendRequester => createDureBackendRequester({
	profileId: "local",
	invalidResponseCode: "project_reader_response_invalid",
	invalidResponseMessage: t("ipc.dureRun.invalidResponse"),
	backendChangedCode: "project_reader_backend_changed",
	backendChangedMessage: t("ipc.dureBackend.generationChanged"),
	requestFailedCode: "project_reader_transport_failed",
	requestFailedMessage: t("ipc.dureRun.requestFailed"),
});

async function projectReader(target: ReaderTarget, readerId?: string): Promise<ProjectReader> {
	const { projectId, authority } = target;
	const change = readerId === undefined ? {} : readerId ? { readerId, backend: authority.profileId } : { off: true };
	const { result } = await localRequest()(
		"projects.reader",
		{ schemaVersion: 1, projectId, ...change },
		{ kind: "exact", authority },
	);
	if (result.state === "refused" && typeof result.message === "string") throw new Error(result.message);
	const { readerId: id, reader, ended, paths, unavailable } = result;
	if (
		result.projectId !== projectId || typeof ended !== "boolean" ||
		!(id === null && reader === null && !ended || isDureDomainIdV1(id) && typeof reader === "string" && reader.trim()) ||
		!Array.isArray(paths) || !paths.length || !paths.every((path) => typeof path === "string" && path.length) ||
		(unavailable != null && (!id || typeof unavailable !== "string"))
	) invalidReader();
	let question: ProjectReader["question"];
	if (result.question != null) {
		const q = asRecord(result.question);
		if (!id || !q || !nonNegativeInteger(q.number) || !q.number ||
			!nonNegativeInteger(q.sinceMs) || q.sinceMs > 8.64e15 || !nonNegativeInteger(q.waiting)) invalidReader();
		question = { number: q.number, sinceMs: q.sinceMs, waiting: q.waiting };
	}
	return { projectId, authority, readerId: id, reader, ended, paths, unavailable: unavailable ?? undefined, question };
}

/** App project IDs differ from Run project IDs. Resolve the folder on this
 * computer, then keep every read and write on the generation that answered. */
export async function readProjectReader(path: string): Promise<ProjectReader | undefined> {
	try {
		const { result, routeAuthority } = await localRequest()(
			"projects.resolve", { schemaVersion: 1, path }, { kind: "complete_selected_snapshot" },
		);
		// No agent has worked in a folder the backend doesn't know, and the
		// reader of an enclosing project governs a different root.
		if (result.project === null || typeof result.root !== "string" || pathKey(result.root) !== pathKey(path)) return;
		const projectId = asRecord(result.project)?.id;
		if (!isDureSlugV1(projectId)) invalidReader();
		return await projectReader({ projectId, authority: routeAuthority });
	} catch (error) {
		if (dureBackendCapabilityMissing(error, "projects.reader") || dureBackendCapabilityMissing(error, "projects.resolve")) return;
		throw error;
	}
}

export function saveProjectReader(target: ReaderTarget, readerId: string) {
	return projectReader(target, readerId);
}

const WAITING = "agent_runtime.pr_review.waiting.v1";
const PERSON_ANSWER = "agent_runtime.pr_review.person_answer.v1";

export interface WaitingReview {
	readonly id: string;
	readonly authorId: string;
	readonly readerId: string;
	readonly reader: string;
	readonly number: number;
	readonly url: string;
	readonly head: string;
	readonly askedMs: number;
	readonly files?: readonly string[];
	/** How many paths the backend left out of `files`. */
	readonly moreFiles?: number;
	readonly authority: DureBackendRouteAuthorityV1;
	readonly canAnswer: boolean;
}

export function isReviewHead(head: unknown): head is string {
	return typeof head === "string" && /^[a-f0-9]{40}(?:[a-f0-9]{24})?$/i.test(head) && !/^0+$/.test(head);
}

/** The transport checks the actual generation before sending. */
export async function readWaitingReviews(profiles: readonly DureBackendProfileSummary[]): Promise<WaitingReview[] | undefined> {
	if (!backendProfileDeclares("local", profiles, WAITING)) return [];
	const response = await localRequest()(WAITING, { schemaVersion: 1 }, { kind: "complete_selected_snapshot" })
		.catch((error) => {
			if (dureBackendCapabilityMissing(error, WAITING)) return undefined;
			throw error;
		});
	if (!response) return;
	const { result, routeAuthority: authority } = response;
	if (authority.profileId !== "local" || authority.target.source !== "local" || !Array.isArray(result.questions)) invalidReader();
	// The backend alone knows whether it can prove who answers: the check
	// that refuses an answer also fills this field.
	const canAnswer = result.canAnswer === true && backendProfileDeclares("local", profiles, PERSON_ANSWER);
	return result.questions.map((value) => waitingReview(value, authority, canAnswer));
}

function waitingReview(value: unknown, authority: DureBackendRouteAuthorityV1, canAnswer: boolean): WaitingReview {
	const question = asRecord(value);
	if (!question) invalidReader();
	const { id, authorId, readerId, reader, number, url, head, askedMs, files, moreFiles } = question;
	if (
		typeof id !== "string" || !/^[1-9]\d*$/.test(id) ||
		!isDureDomainIdV1(authorId) || !isDureDomainIdV1(readerId) ||
		typeof reader !== "string" || !reader.trim() || !positiveInteger(number) ||
		typeof url !== "string" || !url.startsWith("https://") || !url.endsWith(`/pull/${number}`) ||
		!isReviewHead(head) || !nonNegativeInteger(askedMs) || askedMs > 8.64e15 ||
		(files !== undefined && (!Array.isArray(files) || !files.every((file) => typeof file === "string" && file.length))) ||
		(moreFiles !== undefined && !positiveInteger(moreFiles))
	) invalidReader();
	return { id, authorId, readerId, reader, number, url, head, askedMs, files, moreFiles, authority, canAnswer };
}

/** A person's decision stays on the generation and full commit they saw. */
export async function answerReview(
	original: WaitingReview,
	choice: { answer: "yes" } | { answer: "not-yet"; reason: string },
) {
	const { id, head, authority, canAnswer } = original;
	if (!canAnswer || authority.profileId !== "local" || authority.target.source !== "local") invalidReader();
	const { result } = await localRequest()(PERSON_ANSWER,
		{ schemaVersion: 1, id, head, ...choice }, { kind: "exact", authority });
	if (result.state === "refused" && typeof result.message === "string") throw new Error(result.message);
	if (result.state === "moved") {
		const { base } = result;
		const question = waitingReview(result.question, authority, canAnswer);
		if (typeof base !== "string" || !base.trim() || question.authorId !== original.authorId ||
			question.readerId !== original.readerId || question.url !== original.url || question.number !== original.number ||
			(question.id === id && question.head === head)) invalidReader();
		return { state: result.state, base, question };
	}
	if (result.state !== choice.answer) invalidReader();
}
