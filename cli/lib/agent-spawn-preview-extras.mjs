/** Optional negotiated preview extras on `agent_spawn.preview`: the project's
 * presentation identity (`agent_spawn.presentation_project.v1`) and the frozen
 * subfolder inside a checkout (`agent_spawn.start_folder.v1`). */

export const AGENT_SPAWN_PRESENTATION_PROJECT_CAPABILITY =
  "agent_spawn.presentation_project.v1";
export const AGENT_SPAWN_START_FOLDER_CAPABILITY = "agent_spawn.start_folder.v1";

/** Capability-gated preview opt-in fields for a preview request. */
export function previewExtraRequestFields(backend, { includePresentationProject, includeStartFolder }) {
  const caps = backend?.profile?.expected?.capabilities;
  return {
    ...(includePresentationProject === true && caps?.includes(AGENT_SPAWN_PRESENTATION_PROJECT_CAPABILITY)
      ? { includePresentationProject: true }
      : {}),
    ...(includeStartFolder === true && caps?.includes(AGENT_SPAWN_START_FOLDER_CAPABILITY)
      ? { includeStartFolder: true }
      : {}),
  };
}

/** Required capabilities contributed by negotiated preview extras. */
export function previewExtraCapabilities(request) {
  return [
    ...(request.includePresentationProject ? [AGENT_SPAWN_PRESENTATION_PROJECT_CAPABILITY] : []),
    ...(request.includeStartFolder ? [AGENT_SPAWN_START_FOLDER_CAPABILITY] : []),
  ];
}

/** Optional keys allowed on a preview request for negotiated extras. */
export function previewExtraRequestKeys(value) {
  return [
    ...(value.includePresentationProject === undefined ? [] : ["includePresentationProject"]),
    ...(value.includeStartFolder === undefined ? [] : ["includeStartFolder"]),
  ];
}

export function validPreviewExtraRequestFields(value) {
  return (
    (value.includePresentationProject === undefined || value.includePresentationProject === true) &&
    (value.includeStartFolder === undefined || value.includeStartFolder === true)
  );
}

/** Expected top-level keys on `agent_spawn.preview` response for negotiated extras. */
export function previewExtraResponseKeys(action, expectedRequest) {
  if (action !== "preview") return [];
  return [
    ...(expectedRequest.includePresentationProject === true ? ["presentationProject"] : []),
    ...(expectedRequest.includeStartFolder === true ? ["startFolder"] : []),
  ];
}

/** Parse and validate negotiated preview extras from `agent_spawn.preview` response. */
export function parsePreviewExtras(value, action, expectedRequest, plan, { exactKeys, validProjectPath }) {
  if (action !== "preview") return {};
  const extras = {};
  if (expectedRequest.includePresentationProject === true) {
    const project = value.presentationProject;
    if (
      !exactKeys(project, ["projectId", "rootId", "repositoryId", "root"]) ||
      project.projectId !== plan.authority.projectId ||
      project.rootId !== plan.authority.rootId ||
      project.repositoryId !== plan.authority.repositoryId ||
      !validProjectPath(project.root)
    ) {
      return null;
    }
    extras.presentationProject = {
      projectId: project.projectId,
      rootId: project.rootId,
      repositoryId: project.repositoryId,
      root: project.root,
    };
  }
  if (expectedRequest.includeStartFolder === true) {
    if (value.startFolder !== null && !validProjectPath(value.startFolder)) return null;
    extras.startFolder = value.startFolder;
  }
  return extras;
}
