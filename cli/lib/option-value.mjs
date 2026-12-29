// What an option takes, for the refusal of one without its value. Its own file,
// because the installed orchestration integration loads it too.

// Commands that read their own options use the same words for shared flags.
// A command can supply a more specific meaning (e.g. a worktree path).
const VALUE_NAMES = {
  "--backend": "a backend profile ID", "-n": "a number of lines", "--lines": "a number of lines",
  "--hide-provider": "a provider ID", "--provider": "a provider ID", "--account": "an account ID or default",
  "--project": "a project name or ID", "-p": "a project name or ID", "--path": "a folder path",
  "--agent": "an agent name or ID", "-a": "an agent name or ID", "--name": "a name", "--agent-name": "a name",
  "--workspace": "a workspace ID", "--space": "a Space name or ID", "--space-id": "a Space ID",
  "--parent": "a parent agent or session ID", "--parent-workspace": "a workspace ID",
  "--from-session": "a session ID", "--strict-session": "a session ID", "--existing-session": "a session ID",
  "--env": "an environment name, ID or default", "--runtime": "a runtime", "--worktree": "a worktree name",
  "--branch": "a branch name", "--base-commit": "a commit", "--setup-command": "a command",
  "--model": "a model name", "--effort": "an effort level", "--notify": "a notification mode",
  "--permission-override": "a permission mode", "--permission-mode": "a permission mode",
  "--send-delivery": "a delivery mode", "--merge-policy": "a merge policy", "--issue": "an issue number",
  "--reporter": "an agent", "--prompt": "prompt text", "--prompt-file": "a path or - for stdin",
  "--deadline-ms": "a deadline in milliseconds", "--probe-budget-ms": "a budget in milliseconds",
  "--cache-ms": "a duration in milliseconds", "--timeout-ms": "a timeout in milliseconds",
  "--timeout": "a timeout in seconds", "--cursor": "a cursor", "--window-label": "a window label",
  "--repo": "a repository path", "--cwd": "a directory", "--install-root": "a folder path",
  "--cron": "a cron expression", "--timezone": "a time zone", "--expected-revision": "a revision number",
  "--expected-operation-id": "an operation ID", "--operation-id": "an operation ID", "--plan-token": "a plan token",
  "--expected-sequence": "a sequence number", "--binding-generation": "a generation number",
  "--credential-generation": "a generation number", "--credential-reference": "a credential reference",
  "--transport-ref": "a transport reference", "--metadata-json": "JSON metadata", "--idempotency-key": "a nonempty key",
  "--task": "a task ID", "--dispatch": "a dispatch ID", "--generation": "a generation number",
  "--file": "a file path", "--result": "result text", "--summary": "summary text", "--instructions": "instructions",
  "--target-panel-id": "a panel ID", "--conversation-id": "a conversation ID", "--desktop-id": "a desktop ID",
  "--contact": "contact details", "--require": "a comma-separated list of checks",
  "--objective": "objective text", "--detail": "details", "--status": "a status", "--request-id": "a request ID",
  "--reply-to": "a message number", "--mention": "an agent name or ID", "--last": "a message count from 1 to 50",
  "--sign-in": "a sign-in ID", "--code": "a code", "--dir": "a directory name", "--hours": "a number of hours",
  "--recipe": "a recipe ID", "--digest": "a SHA256 digest", "--note": "note text", "--observations": "JSON observations",
  "--option": "a label", "--field": "a label or LABEL=VALUE", "--withdraw": "a message number",
  "--replaces": "a message number", "--decisions-read": "a decision number", "--otherwise": "text",
  "--by": "a time", "--in": "a duration", "--id": "an ID", "--revision": "a revision number",
  "--groups": "a JSON array", "--go-on-with": "a JSON array", "--accounts": "a JSON array",
  "--host": "an app SSH host ID", "--hostname": "a hostname", "--user": "an SSH user", "--port": "an SSH port number",
  "--forward": "a port from 1 to 65535", "--stop": "a port from 1 to 65535", "--identity-file": "a key file path",
  "--fingerprint": "a SHA256 host key fingerprint", "--args-json": "a JSON object",
  "--expected-episode": "the episode number from dure client unopened get",
  "--reference-panel-id": "a panel ID", "--direction": "below or right", "--target": "a target ID",
  "--from-space-id": "a Space ID", "--profile": "a backend profile ID", "--section": "a section name",
  "--pid": "a process ID", "--display": "a display number", "--app": "an app name", "--text": "text",
  "--key": "a key", "--to": "a recipient", "--from": "a sender",
  "--body": "message text", "--subject": "a subject", "--type": "a type", "--title": "a title",
  "--spec": "a specification", "--deps": "dependencies", "--assignee": "an assignee", "--question": "a question",
  "--options": "a list of options", "--resolution": "a resolution", "--types": "a list of types",
  "--projection": "a projection", "--enabled": "true or false", "--continue-after-reset": "true or false",
};

export function missingOptionValue(option, value = VALUE_NAMES[option]) {
  if (option === "--kind") return "--kind takes bug, idea or other.";
  return `${option} needs ${value ?? "a value"}.`;
}
