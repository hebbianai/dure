import { cellWidth, fitCells } from "./session-tui-model.mjs";
import { nameOrShortId, shortIds } from "./short-id.mjs";

const count = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
const share = new Intl.NumberFormat("en", { style: "percent", maximumFractionDigits: 1 });
const ratio = (part, all) => all ? share.format(part / all) : "—";
const modelKey = (m) => `${m.providerId}\n${m.model ?? ""}`;

export const tokens = (row) => row.input + row.cached + (row.cacheWrite ?? 0) + row.output;

function modelLine(label, model, complete) {
  const n = (field) => {
    if (!model) return complete ? "0" : "—";
    return model[field] === null ? "—" : count.format(model[field]);
  };
  const observed = complete && model?.model;
  const portion = observed ? ratio(tokens(model), model.modelTokens) : "—";
  const forks = observed && !model.breakdown.unknown.calls ? ratio(tokens(model.breakdown.forks), tokens(model)) : "—";
  return [label, n("calls"), n("input"), n("cached"), n("cacheWrite"), n("output"), portion, forks];
}

function columns(rows) {
  const widths = rows[0].map((_, i) => i && Math.max(...rows.map((line) => line[i]?.length ?? 0)));
  const width = 80 - widths.reduce((n, w) => n + w + 2, -2);
  return rows.map(([label, ...values]) => {
    if (!values.length) return label;
    return [fitCells(label, width), ...values.map((s, i) => s.padStart(widths[i + 1]))].join("  ");
  });
}

// Match both windows by identity. A missing row in an unfinished scan is unknown.
export function agentLines(current, hours, backend) {
  const windows = current.previous ? [current, current.previous] : [current];
  const grouped = new Map();
  for (const [i, window] of windows.entries()) {
    for (const agent of window.agents) {
      const key = agent.agentId;
      if (!grouped.has(key)) grouped.set(key, { agent, models: new Map(), entries: [], used: 0 });
      const group = grouped.get(key);
      group.entries[i] = agent;
      for (const m of agent.models) {
        if (i === 0) group.used += tokens(m);
        const model = modelKey(m);
        if (!group.models.has(model)) group.models.set(model, []);
        group.models.get(model)[i] = m;
      }
    }
  }
  if (!grouped.size) return [];
  const brief = shortIds([...grouped.keys()].filter(Boolean));
  const rows = [["AGENT / MODEL", "CALLS", "INPUT", "CACHED", "WRITES", "OUTPUT", "MODEL", "FORKS"]];
  for (const { agent, entries, models } of [...grouped.values()].sort((a, b) => b.used - a.used)) {
    const name = agent.agentId ? nameOrShortId(agent.agentName, agent.agentId, brief) : "Unattributed";
    const id = agent.agentId && agent.agentName !== agent.agentId ? " · " + fitCells(brief(agent.agentId), 32).trimEnd() : "";
    const logins = entries[0]?.loginCount;
    const label = logins ? ` · ${logins} known login${logins === 1 ? "" : "s"}` : "";
    const suffix = id + label + (entries.some((entry) => entry.uncertain) ? " ?" : "");
    rows.push([fitCells(name, 80 - cellWidth(suffix)).trimEnd() + suffix]);
    for (const pair of models.values()) {
      const m = pair[0] ?? pair[1];
      const model = m.model ?? "Unknown model";
      rows.push(modelLine(`  ${m.providerId} · ${model}`, pair[0], current.complete));
      if (current.previous) rows.push(modelLine("    previous", pair[1], current.previous.complete));
    }
  }
  const period = current.previous ? `last ${hours}h and previous ${hours}h` : `last ${hours}h`;
  return [
    fitCells(`Agents across logins on ${backend} · ${period}`, 80).trimEnd(),
    ...columns(rows),
    "MODEL = agent’s share of this model’s recorded tokens on this host.",
    "FORKS = forks’ share of this agent’s tokens on that model.",
    "Raw tokens include cache reads and reported writes. No plan usage is inferred.",
    "— means unavailable.", "",
  ];
}
