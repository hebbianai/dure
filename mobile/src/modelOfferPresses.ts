/**
 * The press that goes on with another model, on the card of an agent its
 * model group's limit stopped (#4621).
 *
 * The computer chooses the model, makes the change and says on the agent's
 * row what comes of it (`presentation.goOnWithModel`). This phone keeps only
 * that its own press is on its way, and one the computer didn't take.
 */

import type { HubAgentSetting, HubAgentSettingRefusal, HubModelOffer } from "@/lib/hub/agentSettingWire";
import type { HubSessions } from "./allSessions";
import type { NeedsYouCard } from "./homeProjection";
import { t } from "./i18n";

/** What the card shows of an offer and its press. */
export interface ModelOfferPress {
  readonly moving: boolean;
  /** Why the last press didn't go through. Already through `t()`. */
  readonly problem?: string;
  readonly run: () => void;
}

const UNCONFIRMED = "agents.chat.recovery.goOnWithModelUnconfirmed";

const REFUSALS: { readonly [Code in HubAgentSettingRefusal]?: string } = {
  agent_unknown: "agentSetting.refused.agentUnknown",
  screen_unreachable: "hub.refused.screenUnreachable",
  apply_failed: "agents.chat.recovery.goOnWithModelFailed",
};

function failedText({ failed, name }: HubModelOffer): string | undefined {
  if (failed === undefined) return undefined;
  if (failed === "unchanged") return t("agents.chat.recovery.goOnWithModelFailed");
  if (failed !== "untold") return t(UNCONFIRMED);
  return `${t("agents.chat.recovery.goOnWithModelUntold", { model: name })} ${t("agents.chat.recovery.goOnAgain")}`;
}

/** The first computer that answers and makes the agent this offer. */
function offeringHub(hubs: readonly HubSessions[], agentId: string, { stop, model }: HubModelOffer): string | undefined {
  return hubs.find(
    ({ reachable, sessions }) =>
      reachable &&
      sessions.some(({ presentation }) => {
        const offer = presentation?.goOnWithModel;
        return presentation?.agentId === agentId && offer?.stop === stop && offer.model === model;
      }),
  )?.hubId;
}

export function createModelOfferPresses(port: {
  readonly apply: (
    hubId: string,
    agentId: string,
    setting: HubAgentSetting,
  ) => Promise<{ readonly applied: boolean; readonly code: HubAgentSettingRefusal | null }>;
  readonly hubs: () => readonly HubSessions[];
  readonly refresh: () => Promise<void>;
  /** The card draws anew. */
  readonly changed: () => void;
}): (card: NeedsYouCard) => ModelOfferPress | undefined {
  /** This phone's last press of each agent, by its ID. */
  const pressed = new Map<string, { readonly stop: string; readonly sending: boolean; readonly problem?: string }>();

  async function press(hubId: string, agentId: string, offer: HubModelOffer): Promise<void> {
    const { stop, model } = offer;
    if (pressed.get(agentId)?.sending) return;
    pressed.set(agentId, { stop, sending: true });
    port.changed();
    let problem: string | undefined;
    try {
      const { applied, code } = await port.apply(hubId, agentId, { kind: "go_on_with_model", stop, model });
      if (!applied) problem = t(REFUSALS[code ?? "unknown"] ?? UNCONFIRMED);
    } catch {
      problem = t(UNCONFIRMED);
    }
    try {
      await port.refresh();
      // The computer answers before its rows say that the model changes.
      const still = () => port.hubs().some((hub) =>
        hub.hubId === hubId && hub.sessions.some(({ presentation }) =>
          presentation?.agentId === agentId && JSON.stringify(presentation.goOnWithModel) === JSON.stringify(offer)));
      if (problem === undefined && still()) await port.refresh();
    } catch {
      // The rows are read again by themselves.
    }
    pressed.set(agentId, { stop, sending: false, ...(problem !== undefined && { problem }) });
    port.changed();
  }

  return ({ view: { agentId, goOnWithModel: offer } }) => {
    if (!agentId || !offer) return undefined;
    const hubId = offeringHub(port.hubs(), agentId, offer);
    if (hubId === undefined) return undefined;
    const own = pressed.get(agentId);
    const mine = own?.stop === offer.stop ? own : undefined;
    const moving = offer.moving === true || mine?.sending === true;
    const problem = moving ? undefined : (mine?.problem ?? failedText(offer));
    return { moving, ...(problem !== undefined && { problem }), run: () => void press(hubId, agentId, offer) };
  };
}
