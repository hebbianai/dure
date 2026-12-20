const record = (value) => value !== null && typeof value === "object" && !Array.isArray(value) ? value : undefined;
const nonEmptyText = (value) => typeof value === "string" && value.trim() ? value : undefined;

const positive = (value) => Number.isSafeInteger(value) && value > 0 ? value : 0;

/** The files a request changes, as the backend lists them: it decides what is
 * outside the working folder. All empty when nobody can tell them, as with a
 * backend that predates the list; undefined when the request changes no file. */
function parsePendingPermissionFiles(request, presentation) {
  const files = { outside: [], inside: [], moreOutside: positive(presentation?.moreFilesOutside), moreInside: positive(presentation?.moreFilesInside) };
  if (!Array.isArray(presentation?.files)) return record(request?.providerRequest)?.method === "item/fileChange/requestApproval" ? files : undefined;
  for (const value of presentation.files) {
    const file = record(value);
    const path = nonEmptyText(file?.path);
    // One that cannot be read is one nobody could place.
    if (!path) { files.moreOutside += 1; continue; }
    const places = ["target", "movedTo", "movedToTarget"].flatMap((field) => nonEmptyText(file[field]) ? [[field, file[field]]] : []);
    files[file.outsideWorkspace === true ? "outside" : "inside"].push({
      path, change: ["add", "delete"].includes(file.change) ? file.change : "update", ...Object.fromEntries(places),
    });
  }
  return files;
}

const fileLines = (files, more) => [...files.flatMap(({ path, target, movedTo, movedToTarget }) => [path,
  ...(target ? [`  actual location: ${target}`] : []), ...(movedTo ? [`  new location: ${movedTo}`] : []),
  ...(movedToTarget ? [`  actual new location: ${movedToTarget}`] : [])]), ...(more > 0 ? [`and ${more} more`] : [])];

/** The files a request changes, as plain English text for Slack and the CLI. */
export function permissionFilesText({ outside, inside, moreOutside, moreInside }) {
  const parts = [];
  if (outside.length + moreOutside > 0) parts.push(["Files outside the working folder:", ...fileLines(outside, moreOutside)]);
  if (inside.length + moreInside > 0) parts.push(["Files in the working folder:", ...fileLines(inside, moreInside)]);
  return parts.length > 0 ? parts.map((lines) => lines.join("\n")).join("\n\n") : "Dure could not tell which files this changes.";
}

export function parsePendingPermissionPresentation(payload) {
  const request = record(payload);
  const presentation = record(request?.presentation);
  const title = nonEmptyText(presentation?.title) ?? nonEmptyText(presentation?.displayName) ?? nonEmptyText(request?.toolName);
  const description = nonEmptyText(presentation?.description);
  const blockedPath = nonEmptyText(presentation?.blockedPath);
  const decisionReason = nonEmptyText(presentation?.decisionReason);
  const files = parsePendingPermissionFiles(request, presentation);
  // A reader of this presentation shows the files too, so a change outside the
  // working folder is whole here as well, once the backend lists it.
  const whole = files && !Array.isArray(presentation?.files) ? false
    : presentation?.whole === true || presentation?.wholeWithFiles === true;
  return {
    ...(title ? { title } : {}), ...(description ? { description } : {}),
    ...(blockedPath ? { blockedPath } : {}), ...(decisionReason ? { decisionReason } : {}),
    ...(files ? { files } : {}),
    ...(whole ? { whole: true } : {}),
    ...(presentation?.allowScope === "turn" ? { allowScope: "turn" } : {}),
  };
}

/** The provider tool whose permission request is a plan-mode exit (Claude). */
const PLAN_APPROVAL_TOOLS = new Set(["ExitPlanMode"]);

/** Whether a permission request asks to leave plan mode and start working. */
export function isPendingPlanApproval(payload) {
  const request = record(payload);
  return typeof request?.toolName === "string" && PLAN_APPROVAL_TOOLS.has(request.toolName);
}

/** Project provider-normalized questions at each presentation boundary. The
 * common conversation timeline deliberately keeps the provider payload opaque. */
export function parsePendingQuestions(payload) {
  const request = record(payload);
  const input = record(request?.input);
  if (!Array.isArray(input?.questions) || input.questions.length === 0) return undefined;
  const questions = [];
  for (const value of input.questions) {
    const question = record(value);
    const questionText = nonEmptyText(question?.question);
    if (!questionText || !Array.isArray(question?.options)) return undefined;
    const id = nonEmptyText(question.id) ?? questionText;
    const options = [];
    for (const optionValue of question.options) {
      const option = record(optionValue);
      const label = nonEmptyText(option?.label);
      if (!label) return undefined;
      const description = nonEmptyText(option?.description);
      options.push({ label, ...(description ? { description } : {}) });
    }
    const header = nonEmptyText(question.header);
    questions.push({ id, question: questionText, ...(header ? { header } : {}), options,
      multiSelect: question.multiSelect === true,
      allowOther: question.allowOther === true || options.length === 0,
      isSecret: question.isSecret === true,
    });
  }
  return questions;
}

/** A web page that may be opened for the person: one on `https`, without a
 * name or password, which can make an address look like another host's. */
function webPage(value) {
  let page;
  try { page = new URL(nonEmptyText(value) ?? ""); } catch { return undefined; }
  return page.protocol === "https:" && !page.username && !page.password ? page : undefined;
}

/** A connector that the provider asks the person to reconnect on a page of
 * its own. The address comes from outside Dure: show `host`, which is where a
 * browser goes, and open `url` only when the person asks to. */
export function parsePendingReconnect(payload) {
  const request = record(payload);
  const reconnect = record(request?.reconnect);
  const connector = nonEmptyText(reconnect?.connector);
  const page = webPage(reconnect?.url);
  if (!connector || !page) return undefined;
  const message = nonEmptyText(record(request.presentation)?.description);
  return { connector, host: page.host, url: page.href, ...(message ? { message } : {}) };
}

/** A waiting request as a reader of plain text shows it. */
export function pendingPresentation(request) {
  if (request.kind === "question") {
    const reconnect = parsePendingReconnect(request.payload);
    return { kind: request.kind, questions: parsePendingQuestions(request.payload), ...(reconnect ? { reconnect } : {}) };
  }
  const { input, presentation } = request.payload ?? {};
  const permission = parsePendingPermissionPresentation(request.payload);
  // The input says it already.
  if (permission.description !== undefined && permission.description === input?.command) delete permission.description;
  const toolName = request.payload?.toolName ?? presentation?.toolName;
  return { kind: request.kind, permission, input, ...(typeof toolName === "string" ? { toolName } : {}),
    ...(isPendingPlanApproval(request.payload) ? { plan: true } : {}) };
}

/** Everything a waiting request asks, as plain English text for Slack and the
 * CLI. The page of a connector to reconnect is opened from Dure alone: Slack
 * itself fetches the addresses in a message, and an agent may read this. */
export function pendingRequestText({ kind, questions, reconnect, permission, toolName, input, plan }) {
  if (reconnect) return [`Reconnect ${reconnect.connector}`, reconnect.message].filter(Boolean).join("\n\n");
  if (kind === "question") {
    return questions?.map((question) => [question.question, ...question.options.map((option) =>
      `• ${option.label}${option.description ? ` — ${option.description}` : ""}`)].join("\n")).join("\n\n") ??
      "Dure could not display this question.";
  }
  // The only title that Claude may give a plan is its tool's name.
  const title = plan ? "Plan ready for review" : permission.title ?? "Permission requested";
  return [title, plan || title === toolName ? undefined : toolName,
    plan ? "Approve the plan to let the agent start working." : undefined,
    permission.description, permission.files && permissionFilesText(permission.files), permission.blockedPath, permission.decisionReason,
    input === undefined ? undefined : JSON.stringify(input, null, 2)].filter(Boolean).join("\n\n");
}

export function buildPendingQuestionAnswers(questions, selections, otherAnswers) {
  const answers = [];
  for (const [index, question] of questions.entries()) {
    const other = otherAnswers[index];
    if (other?.trim()) { answers.push([question.id, other]); continue; }
    const selected = selections[index];
    if (!selected?.size) return undefined;
    const labels = [...selected].sort((left, right) => left - right)
      .flatMap((optionIndex) => question.options[optionIndex] ? [question.options[optionIndex].label] : []).join(", ");
    if (!labels) return undefined;
    answers.push([question.id, labels]);
  }
  return Object.fromEntries(answers);
}

export function presentPendingAnswer(request, answer) {
  const value = record(answer);
  const decision = ["allow", "deny"].includes(value?.decision) ? value.decision : undefined;
  const questions = request.kind === "question" ? parsePendingQuestions(request.payload) ?? [] : [];
  const answers = record(value?.answers);
  const reconnect = request.kind === "question" ? parsePendingReconnect(request.payload)?.connector : undefined;
  return {
    ...(decision ? { decision } : {}),
    ...(reconnect ? { reconnect } : {}),
    ...(request.kind === "permission" ? { permission: parsePendingPermissionPresentation(request.payload) } : {}),
    questions: questions.flatMap((question) => typeof answers?.[question.id] === "string" ? [{
      question: question.question,
      answer: question.isSecret ? null : answers[question.id],
    }] : []),
  };
}
