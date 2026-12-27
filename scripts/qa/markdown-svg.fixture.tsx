import type { IDockviewPanelProps } from "dockview-react";
import { createRoot } from "react-dom/client";
import { FileDocumentIOContext } from "@/components/files/fileDocumentIOContext";
import { FileViewerPanel, type FileViewerParams } from "@/components/files/FileViewerPanel";
import { fileDocumentIO } from "@/lib/files/fileDocumentIO";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene");
const namespace = 'xmlns="http://www.w3.org/2000/svg"';
const adaptive = `<style>
    :root { color-scheme: light dark }
    text { fill: light-dark(#152c45, #f5f9ff) }
    @media (prefers-color-scheme: dark) {
      rect, path { stroke: #e3edff }
      rect { fill: none }
    }
  </style>`;
const flow = `<svg ${namespace} viewBox="0 0 480 112">
  <title>Draft to review</title>${scene === "scheme" ? adaptive : ""}
  <g stroke="#365276" stroke-width="2" fill="#edf4ff">
    <rect x="16" y="24" width="160" height="64" rx="8"/>
    <path d="M176 56H304 M293 48L304 56L293 64" fill="none"/>
    <rect x="304" y="24" width="160" height="64" rx="8"/>
  </g>
  <g font-family="sans-serif" font-size="20" text-anchor="middle">
    <text x="96" y="63">Draft</text>
    <text x="384" y="63">Review</text>
  </g>
</svg>`;

function timeline(vertical: boolean) {
  const labels = ["Draft", "Review", "Revise", "Approve", "Publish", "Archive"];
  const stops = labels.map((label, index) => {
    const step = 80 + index * 240;
    return `<g transform="translate(${vertical ? 90 : step} ${vertical ? step : 60})">
      <rect x="-70" y="-28" width="140" height="56" rx="8" fill="#edf4ff" stroke="#365276"/>
      <text text-anchor="middle" font-family="sans-serif" font-size="22" y="8">${label}</text>
    </g>`;
  });
  return `<svg ${namespace} ${vertical ? 'width="180" height="1360"' : 'width="1360" height="120"'}>
    <title>Publishing schedule</title>
    <path stroke="#365276" stroke-width="3" d="${vertical ? "M90 80v1200" : "M80 60h1200"}"/>
    ${stops.join("\n")}
  </svg>`;
}

const fence = (source: string) => `\`\`\`svg\n${source}\n\`\`\``;
const tall = scene === "tall";
const body = tall || scene === "wide" ? timeline(tall) : flow;
const content = scene === "probe"
  ? [flow, new URLSearchParams(location.search).get("svg")!].map(fence).join("\n\n")
  : `# Publishing schedule\n\n${fence(body)}\n\nEach change needs a review before publication.`;
const props = {
  params: { path: "/docs/schedule.md", source: "local" },
  api: { id: "file:markdown", setTitle() {} },
} as IDockviewPanelProps<FileViewerParams>;

await ensureLangLoaded("en");
setLang("en");
if (scene === "source") {
  const observer = new MutationObserver(() => {
    const button = document.querySelector<HTMLButtonElement>(`button[aria-label="${t("panels.fileViewer.showSource")}"]`);
    if (button) {
      observer.disconnect();
      button.click();
    }
  });
  observer.observe(document.body, { childList: true, subtree: true });
}
createRoot(document.getElementById("root")!).render(
  <FileDocumentIOContext.Provider value={{
    ...fileDocumentIO,
    readDraft: async () => null,
    read: async ({ path }) => ({ name: "schedule.md", path, kind: "markdown", content, size: content.length, truncated: false }),
  }}>
    <FileViewerPanel {...props} />
  </FileDocumentIOContext.Provider>,
);
