/** What `--permission-override` takes, each with the permission mode the backend
 * records for it. */
export const PERMISSION_OVERRIDE_MODES = Object.freeze({
  require_approvals: "default",
  auto_edit: "auto_edit",
  bypass_approvals: "skip_permissions",
});

export const isPermissionOverride = (value) =>
  typeof value === "string" && Object.hasOwn(PERMISSION_OVERRIDE_MODES, value);
