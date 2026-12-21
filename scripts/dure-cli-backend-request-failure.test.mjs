import { describe, expect, it } from "vitest";
import { BackendProfileError } from "../cli/lib/backend-profiles.mjs";
import { backendRequestFailure } from "../cli/lib/backend-request-failure.mjs";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import { ClaudeStructuredRuntimeBundleError } from "../cli/lib/claude-structured-runtime.mjs";
import { LocalBackendError, bundleRuntimeError } from "../cli/lib/local-backend-error.mjs";

describe("backend request failure projection", () => {
  it.each([
    ["recovering", { status: "recovering", retryable: true }],
    [
      "cli_update_required",
      {
        status: "cli_update_required",
        retryable: false,
        action: {
          label: "Update Dure App",
          command: "dure install --global",
        },
      },
    ],
  ])("projects canonical local backend receipt %s", (code, lifecycle) => {
    expect(backendRequestFailure(new LocalBackendError(code))).toMatchObject({
      code,
      ...lifecycle,
    });
  });

  it.each([
    [undefined, { label: "Update Dure App", command: "dure install --global" }],
    ["/install/launcher/dure.mjs", { label: "Use the current Dure CLI", command: "/install/launcher/dure.mjs" }],
  ])("projects a CLI older than the running backend with its replacement (%s)", (currentCli, action) => {
    expect(backendRequestFailure(new LocalBackendError("cli_older_than_backend", { currentCli }))).toEqual({
      code: "cli_older_than_backend",
      message: expect.stringMatching(/^this dure CLI is older than the running Dure backend, which no longer serves it; /),
      status: "cli_update_required",
      retryable: false,
      action,
    });
  });

  it("projects a bundle other users can change with its own repair and the part refused (#3216)", () => {
    const refusal = bundleRuntimeError(
      new ClaudeStructuredRuntimeBundleError("entrypoint_invalid", { fault: "writable_by_others" }),
    );
    expect(backendRequestFailure(refusal)).toEqual({
      code: "cli_bundle_writable",
      message: "a file of this Dure CLI bundle can be changed by its group or by other users " +
        "(entrypoint_invalid), so the backend won't run it; run `dure install --global` to remove that write access",
      status: "cli_update_required",
      retryable: false,
      action: { label: "Reinstall the Dure CLI", command: "dure install --global" },
    });
    // Any other refused part needs an update, and still says which part it is.
    expect(
      backendRequestFailure(
        bundleRuntimeError(new ClaudeStructuredRuntimeBundleError("payload_incomplete")),
      ),
    ).toEqual({
      code: "cli_update_required",
      message: "this Dure CLI bundle's Claude runtime is invalid (payload_incomplete); " +
        "update Dure App, then run `dure install --global` to refresh the verified CLI bundle",
      status: "cli_update_required",
      retryable: false,
      action: { label: "Update Dure App", command: "dure install --global" },
    });
  });

  it("preserves non-lifecycle local backend errors without inventing a receipt", () => {
    const failure = backendRequestFailure(
      new LocalBackendError("local_backend_descriptor_invalid"),
    );
    expect(failure).toMatchObject({ code: "local_backend_descriptor_invalid" });
    expect(failure).not.toHaveProperty("status");
    expect(failure).not.toHaveProperty("retryable");
    expect(failure).not.toHaveProperty("action");
  });

  it("preserves exact backend profile errors", () => {
    expect(
      backendRequestFailure(
        new BackendProfileError("backend_profiles_selection_not_found"),
      ),
    ).toMatchObject({ code: "backend_profiles_selection_not_found" });
  });

  it("preserves validated remote transport details", () => {
    expect(
      backendRequestFailure(
        new BackendTransportError("backend_transport_remote_error", {
          details: { code: "remote_busy", disposition: "retry_same" },
        }),
        { id: "remote-a", transport: { kind: "ssh" } },
      ),
    ).toMatchObject({
      code: "backend_transport_remote_error",
      remoteCode: "remote_busy",
      disposition: "retry_same",
    });
  });

  it("fails closed for an untyped error", () => {
    expect(backendRequestFailure(new Error("untyped"))).toMatchObject({
      code: "backend_transport_unavailable",
    });
  });
});
