import React from "react";
import type { SessionConflict } from "@portable/protocol";
import type {
  Project,
  ProjectResource as Resource,
  Snapshot,
} from "../../types.js";
import { displayText } from "../library/resource-presentation.js";
import { SessionDetail } from "../sessions/session-detail.js";
import { SkillDetail } from "../skills/skill-detail.js";
import { MemoryDetail } from "./memory-detail.js";
import { memoryChangeEvidence } from "./change-evidence.js";
import { useSkillMetadata } from "../skills/use-skill-summaries.js";
import {
  useResourceActions,
  type Run,
} from "../library/use-resource-actions.js";
import type { ResourceView } from "./use-resource-view.js";

export interface ResourceDetailProps {
  scope: string;
  resource: Resource;
  displayTitle: string;
  project: Project;
  user: string | null;
  deviceId: string;
  busy: boolean;
  accessRequest?: React.ReactNode;
  conflicts: SessionConflict[];
  view: ResourceView;
  act: Run;
  state: Snapshot;
  offline?: boolean;
  onRefresh: () => Promise<void>;
  onNotice: (message: string) => void;
  onGovernance?: () => void;
  onError: (message: string) => void;
}

export function ResourceDetail(props: ResourceDetailProps) {
  const {
    resource,
    view,
    act,
    onNotice,
    displayTitle,
    state,
    offline = false,
    onRefresh,
  } = props;
  const skill = useSkillMetadata(resource, props.scope);
  const title = displayText(skill?.name || displayTitle);
  const actions = useResourceActions({
    act,
    resource,
    user: props.user,
    sessionSelection: view.sessionSelection,
    onNotice,
    scope: JSON.stringify([
      props.scope,
      props.project.id,
      props.project.path,
      props.project.sources,
    ]),
  });
  if (resource.kind === "skill")
    return (
      <SkillDetail
        resource={resource}
        title={title}
        skill={skill}
        project={props.project}
        user={props.user}
        busy={props.busy}
        accessRequest={props.accessRequest}
        view={view}
        actions={actions}
        state={state}
        offline={offline}
        onRefresh={onRefresh}
        onNotice={onNotice}
        onError={props.onError}
        onGovernance={props.onGovernance}
      />
    );
  if (resource.kind === "session")
    return (
      <SessionDetail
        key={resource.resourceId}
        scope={props.scope}
        resource={resource}
        title={title}
        project={props.project}
        user={props.user}
        deviceId={props.deviceId}
        busy={props.busy}
        accessRequest={props.accessRequest}
        conflicts={props.conflicts}
        view={view}
        actions={actions}
        offline={offline}
        onError={props.onError}
      />
    );
  return (
    <MemoryDetail
      resource={resource}
      title={title}
      project={props.project}
      user={props.user}
      deviceId={props.deviceId}
      busy={props.busy}
      accessRequest={props.accessRequest}
      conflicts={props.conflicts}
      view={view}
      actions={actions}
      changeEvidence={memoryChangeEvidence(
        resource,
        state.reviewRequests,
        props.user,
      )}
      offline={offline}
      onError={props.onError}
    />
  );
}
