import { afterEach, describe, expect, it, vi } from "vitest";
import {
  buildErrorReportBundle,
  type BuildErrorReportOptions,
  createErrorIncident,
  currentErrorReportAppMetadata,
  type ErrorDiagnosticReference,
  type ErrorIncident,
  type ErrorIncidentBoundary,
  type ErrorReportSurface,
  redactErrorReportText,
  serializeErrorReportBundle,
} from "@/lib/platform/errorIncident";
import values from "@/lib/platform/errorReportValues.json";

const app = {
  frontendBuildId: "0.1.4+abc123",
  channel: "dev-error-report",
};

afterEach(() => {
  vi.unstubAllEnvs();
});

describe("error report app channel", () => {
  it("prefers the canonical Vite channel over the legacy compatibility input", () => {
    vi.stubEnv("VITE_DURE_APP_CHANNEL", "dev-canonical-a1b2c3d4");
    vi.stubEnv("VITE_HEBBIAN_APP_CHANNEL", "dev-legacy-decoy-a1b2c3d4");

    expect(currentErrorReportAppMetadata().channel).toBe(
      "dev-canonical-a1b2c3d4",
    );
  });
});

describe("error report redaction", () => {
  it("removes full paths while retaining the source basename and position", () => {
    const source = [
      "at render (/Users/jay/private/HebbianIDE/src/App.tsx:41:9)",
      "at win (C:\\Users\\jay\\secret\\Window.tsx:12:4)",
      "at home (~/projects/private/main.ts:7:2)",
    ].join("\n");

    const redacted = redactErrorReportText(source);

    expect(redacted).toContain("[path]/App.tsx:41:9");
    expect(redacted).toContain("[path]\\Window.tsx:12:4");
    expect(redacted).toContain("[path]/main.ts:7:2");
    expect(redacted).not.toContain("/Users/jay");
    expect(redacted).not.toContain("C:\\Users\\jay");
    expect(redacted).not.toContain("~/projects");
  });

  it("removes credentials, environment values, email, and URL authority/query", () => {
    const source =
      'token="secret-value" Authorization=Bearer_abc PATH=/private/bin ' +
      "Bearer abc.def.ghi user@example.com " +
      "https://errors.example.test/project?access_token=secret " +
      "http://localhost:1420/src/App.tsx?token=secret";

    const redacted = redactErrorReportText(source);

    expect(redacted).toContain('token="[redacted]"');
    expect(redacted).toContain('Authorization="[redacted]"');
    expect(redacted).toContain("PATH=[redacted]");
    expect(redacted).toContain("[email]");
    expect(redacted).toContain("[url]");
    expect(redacted).toContain("app://src/App.tsx");
    expect(redacted).not.toContain("secret-value");
    expect(redacted).not.toContain("errors.example.test");
    expect(redacted).not.toContain("access_token");
  });

  it("bounds attacker-controlled exception text after redaction", () => {
    expect(redactErrorReportText("x".repeat(100), 24)).toBe(
      `${"x".repeat(24)}\n…[truncated]`,
    );
  });
});

describe("error report bundle", () => {
  it("creates a deterministic fingerprint across line-number changes", () => {
    const first = buildErrorReportBundle(
      createErrorIncident({
        boundary: "diff-window",
        surface: "diff-window",
        error: Object.assign(new Error("render failed"), {
          stack: "Error: render failed\n at Diff (/Users/a/Diff.tsx:10:2)",
        }),
        occurredAt: "2026-07-29T10:00:00Z",
      }),
      { app, createdAt: "2026-07-29T10:01:00Z" },
    );
    const second = buildErrorReportBundle(
      createErrorIncident({
        boundary: "diff-window",
        surface: "diff-window",
        error: Object.assign(new Error("render failed"), {
          stack: "Error: render failed\n at Diff (/Users/b/Diff.tsx:99:17)",
        }),
        occurredAt: "2026-07-29T10:05:00Z",
      }),
      { app, createdAt: "2026-07-29T10:06:00Z" },
    );

    expect(first.incident.fingerprint).toBe(second.incident.fingerprint);
    expect(first.incident.surface).toBe("diff-window");
  });

  it("serializes only the redacted, reviewable v1 contract", () => {
    const report = buildErrorReportBundle(
      createErrorIncident({
        boundary: "app",
        surface: "main",
        error: new Error("failed in /Users/jay/secret/project.ts"),
        componentStack: "\n at Project (/Users/jay/secret/Project.tsx:5:1)",
        diagnostics: [
          {
            kind: "hmux_connection",
            code: "stale_transport",
            reference: "receipt-123",
          },
        ],
        occurredAt: "2026-07-29T10:00:00Z",
      }),
      {
        app,
        createdAt: "2026-07-29T10:01:00Z",
        notes: "재현 경로 /Users/jay/repo/private.md token=hidden",
      },
    );
    const serialized = serializeErrorReportBundle(report);

    expect(report).toMatchObject({
      schemaVersion: 1,
      kind: "dure.error-report",
      app,
      incident: {
        boundary: "app",
        surface: "main",
      },
      diagnostics: [
        {
          kind: "hmux_connection",
          code: "stale_transport",
          reference: "receipt-123",
        },
      ],
      privacy: {
        redactionVersion: 1,
      },
    });
    expect(serialized.endsWith("\n")).toBe(true);
    expect(serialized).toContain("[path]/project.ts");
    expect(serialized).toContain('token=\\"[redacted]\\"');
    expect(serialized).not.toContain("/Users/jay");
    expect(serialized).not.toContain("hidden");
  });

  it("preserves safe crate-relative code places on backend_loop diagnostics and redacts unsafe paths", () => {
    const report = buildErrorReportBundle(
      createErrorIncident({
        boundary: "backend-loop",
        surface: "main",
        error: new Error(
          "Background loop pull_requests keeps panicking at control-plane/src/pull_requests.rs:42 (Dure 0.3.171)",
        ),
        diagnostics: [
          {
            kind: "backend_loop",
            code: "pull_requests",
            reference: "control-plane/src/pull_requests.rs:42",
          },
          {
            kind: "backend_loop",
            code: "schedules",
            reference: "/Users/alice/secret/schedules.rs:10",
          },
          {
            kind: "backend_version",
            code: "0.3.171",
          },
        ],
        occurredAt: "2027-01-02T00:00:00Z",
      }),
      { app, createdAt: "2027-01-02T00:01:00Z" },
    );

    expect(report.incident.boundary).toBe("backend-loop");
    expect(report.diagnostics).toEqual([
      {
        kind: "backend_loop",
        code: "pull_requests",
        reference: "control-plane/src/pull_requests.rs:42",
      },
      {
        kind: "backend_loop",
        code: "schedules",
        reference: "redacted_reference",
      },
      {
        kind: "backend_version",
        code: "0.3.171",
      },
    ]);
  });
});

/** Nothing optional, so a new field is a type error until the sample has it. */
type Complete<T> = T extends object
  ? { [K in keyof T]-?: Complete<T[K]> }
  : T;

describe("error report values shared with the desktop's save", () => {
  it("lists a surface for every boundary", () => {
    for (const surface of Object.values(values.boundaries)) {
      expect(Object.keys(values.surfaces)).toContain(surface);
    }
  });

  it("keeps the types to the listed values", () => {
    // @ts-expect-error An unlisted boundary.
    const boundary: ErrorIncidentBoundary = "unlisted";
    // @ts-expect-error An unlisted surface.
    const surface: ErrorReportSurface = "unlisted";
    // @ts-expect-error An unlisted diagnostic kind.
    const kind: ErrorDiagnosticReference["kind"] = "unlisted";

    expect(Object.keys(values.boundaries)).not.toContain(boundary);
    expect(Object.keys(values.surfaces)).not.toContain(surface);
    expect(Object.keys(values.diagnosticKinds)).not.toContain(kind);
  });

  // `src-tauri/src/error_report.rs` saves this file with its real check. After
  // an intended change, `vitest run -u` writes it again.
  it("builds the complete report that the desktop's test saves", async () => {
    const diagnostics: Record<
      ErrorDiagnosticReference["kind"],
      Complete<Omit<ErrorDiagnosticReference, "kind">>
    > = {
      backend_loop: { code: "sample_loop", reference: "sample/src/loop.rs:12" },
      backend_receipt: { code: "sample_receipt", reference: "receipt-1" },
      backend_version: { code: "0.0.1", reference: "build-1" },
      hmux_connection: { code: "sample_connection", reference: "connection-1" },
      render: { code: "sample_render", reference: "render-1" },
    };
    const incident: Complete<ErrorIncident> = {
      boundary: "app",
      surface: "main",
      occurredAt: "2027-01-02T00:00:00.000Z",
      error: {
        name: "SampleError",
        message: "sample failure",
        stack: "SampleError: sample failure\n at Sample (src/Sample.tsx:1:2)",
      },
      componentStack: "\n at Sample (src/Sample.tsx:1:2)",
      diagnostics: Object.entries(diagnostics).map(([kind, rest]) => ({
        kind: kind as ErrorDiagnosticReference["kind"],
        ...rest,
      })),
    };
    const options: Complete<BuildErrorReportOptions> = {
      app: { frontendBuildId: "0.0.1+sample", channel: "sample" },
      createdAt: "2027-01-02T00:01:00.000Z",
      notes: "sample notes",
    };

    await expect(
      serializeErrorReportBundle(buildErrorReportBundle(incident, options)),
    ).toMatchFileSnapshot(
      "../../../src-tauri/testdata/error-report-v1.json",
    );
  });
});
