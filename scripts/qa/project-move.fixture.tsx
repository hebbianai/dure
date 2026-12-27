import { createRoot } from "react-dom/client";
import { AgentProjectMove } from "@/components/agents/AgentProjectMove";
import { localAgentProjectMovePort } from "@/lib/agents/agentProjectMovePort";
import { setLang } from "@/lib/i18n";
import { evidence } from "./project-move.fixture-actions";
import "@/index.css";

setLang("en");
Object.assign(window, { projectMoveEvidence: evidence });
const query = new URLSearchParams(location.search);
const before = query.has("before");
// The Agent's backend refuses every move of it, as for an unsupported version.
const refusal = query.has("refused") ? "agent_project_move_provider_version_unsupported" : null;
document.documentElement.classList.toggle("dark", query.has("dark"));
createRoot(document.getElementById("root")!).render(
  <main className="mx-auto max-w-3xl p-6 text-foreground">
    <div className="flex items-center justify-between border-b pb-3">
      <h1 className="text-sm font-medium">Conversation · Original project</h1>
      {!before && <AgentProjectMove port={localAgentProjectMovePort("fixture-agent")} readRefusal={async () => refusal} />}
    </div>
    <p className="mt-8 text-sm text-muted-foreground">Existing conversation history remains available.</p>
  </main>,
);
