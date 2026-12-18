import {
  BackendProfileError,
  backendProfilesErrorReport,
} from "./backend-profiles.mjs";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { BackendTransportError, backendTransportErrorReport } from "./backend-transport.mjs";
import {
  LocalBackendError,
  localBackendErrorReport,
} from "./local-backend-error.mjs";

/** Whether `error` is a backend request's own failure, which
 * backendRequestFailure reports as it is. */
export function isBackendRequestError(error) {
  return error instanceof LocalBackendError || error instanceof BackendProfileError ||
    error instanceof BackendTransportError;
}

function projectLocalBackendReceipt(report) {
  return {
    ...report.error,
    ...(report.status === undefined
      ? {}
      : { status: report.status, retryable: report.retryable }),
    ...(report.action === undefined ? {} : { action: { ...report.action } }),
  };
}

export function backendRequestFailure(error, profile) {
  if (error instanceof LocalBackendError) {
    return projectLocalBackendReceipt(localBackendErrorReport(error));
  }
  if (error instanceof BackendProfileError) {
    return backendProfilesErrorReport(error).error;
  }
  return backendTransportErrorReport(error, profile).error;
}

/** Why the selected backend can't do `what`, or null when its profile
 * declares `capability`. */
export function backendCapabilityUnsupported(backend, capability, what) {
  if (backend?.profile?.expected?.capabilities?.includes(capability) === true) return null;
  return {
    code: "backend_capability_unsupported",
    message: `The selected backend can't ${what}. ${backendUpdateAdvice(backend?.profile)}.`,
    details: { capability },
  };
}

/**
 * The error envelope a backend-profile command client prints. Each client
 * fixes its wire identity and limits once; `decorate` adds a client's own
 * guidance to a backend failure's detail.
 */
export function backendCommandErrorReports({
  schemaVersion,
  apiVersion,
  kind,
  defaultDeadlineMs,
  limits,
}) {
  function errorReport(action, code, observedAtMs, durationMs, details = {}) {
    const { deadlineMs = defaultDeadlineMs, ...error } = details;
    return {
      schemaVersion,
      apiVersion,
      kind,
      action,
      complete: false,
      observedAtMs,
      durationMs,
      source: { kind: "backend_profile", appDaemonRequired: false },
      limits: { deadlineMs, ...limits },
      error: { code, ...error },
    };
  }

  function backendErrorReport(action, error, profile, startedAt, deadlineMs, decorate = (detail) => detail) {
    const observedAtMs = Date.now();
    const { code, ...detail } = backendRequestFailure(error, profile);
    return errorReport(action, code, observedAtMs, Math.max(0, observedAtMs - startedAt), {
      deadlineMs,
      ...(profile ? { profileId: profile.id } : {}),
      ...decorate(detail),
    });
  }

  return { errorReport, backendErrorReport };
}
