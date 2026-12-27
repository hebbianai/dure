import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
  claimCliRequest,
  completeCliRequest,
} from "@/lib/cli/cliRequestBroker";
import { resolveCliSpaceId } from "@/lib/cli/cliSpaceIdentity";
import { routeCliRequestToSpaceOwner } from "@/lib/cli/cliSpaceOwnerRouting";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import {
  resolveDesktopActivationTarget,
  resolveSpaceActivationTarget,
} from "@/lib/workspace/desktop/desktopActivation";
import { useStore } from "@/store";

async function handleSpaceActivate(
  params: Record<string, unknown>,
  reqId: string,
  legacyAction: boolean,
) {
  let space: ReturnType<typeof resolveSpaceActivationTarget>;
  try {
    const spaceId = resolveCliSpaceId(params, { required: true });
    const route = await routeCliRequestToSpaceOwner({
      reqId, params, action: legacyAction ? "desktop.activate" : "space.activate",
    });
    if (route.kind === "elsewhere") return null;
    space = legacyAction
      ? resolveDesktopActivationTarget(useStore.getState().spaces, spaceId)
      : resolveSpaceActivationTarget(useStore.getState().spaces, spaceId);
  } catch (error) {
    if (!(await claimCliRequest(reqId))) return null;
    return {
      ok: false,
      error: {
        code: error instanceof PaneCommandError ? error.code : "invalid_request",
        message: error instanceof Error ? error.message : String(error),
      },
    };
  }
  if (!(await claimCliRequest(reqId))) return null;
  useStore.getState().setActiveSpace(space.id, "reveal");
  const identity = {
    windowLabel: getCurrentWebviewWindow().label,
    id: space.id,
    spaceId: space.id,
    desktopId: space.id,
    name: space.name,
    active: useStore.getState().activeSpaceId === space.id,
  };
  return {
    ok: true,
    space: identity,
    /** @deprecated Use `space`. */
    desktop: identity,
  };
}

export async function handleSpaceActivationCliRequest(
  params: Record<string, unknown>,
  reqId: string,
) {
  const result = await handleSpaceActivate(params, reqId, false);
  if (!result) return;
  await completeCliRequest(reqId, result, "space.activate");
}

/** @deprecated Use `handleSpaceActivationCliRequest`. */
export async function handleDesktopActivationCliRequest(
  params: Record<string, unknown>,
  reqId: string,
) {
  const result = await handleSpaceActivate(params, reqId, true);
  if (!result) return;
  await completeCliRequest(reqId, result, "desktop.activate");
}
