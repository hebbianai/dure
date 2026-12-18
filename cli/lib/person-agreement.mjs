// An agreement that is a person's to give, refused inside an Agent's session
// (#2046). It keeps an Agent that is in a hurry from deciding for somebody;
// it is no security check, since a process can change its own environment.
import { agentDisplayName } from "./client-registry.mjs";
import { callerAgent } from "./caller-agent.mjs";

export const PERSON_AGREEMENT_REQUIRED = "person_agreement_required";

/** The refusal of `flag` inside an Agent, or null for a person, also one in a
 * Dure terminal pane: a Session no Agent is bound to. `decision` is what the
 * flag decides, `elsewhere` where the app offers it. A Session whose Agent
 * can't be looked up is refused too, with that reason. */
export async function refuseAgreementByAgent({ flag, decision, elsewhere, environment = process.env,
  loadRegistry = () => ({ state: "absent", agents: [] }), identify = callerAgent }) {
  const { source, agents, unread } = await identify({ loadRegistry, environment });
  const [agent] = agents;
  if (source !== "caller_agent" && !agent && !unread) return null;
  const where = agent ? `This command runs inside the agent ${agentDisplayName(agent) || agent.id}`
    : unread ? `Dure can't tell whether this command runs inside an agent (${unread})` : "This command runs inside an agent";
  return { code: PERSON_AGREEMENT_REQUIRED, message: `${where}, and ${flag} is for the person to give: ${decision}. ` +
    `Nothing was stopped or changed. Ask them to ${elsewhere}, or to run the same command in their own terminal. ` +
    "This is a reminder for agents, not a security check." };
}
