import {
  invoke as nativeInvoke,
  type InvokeArgs,
  type InvokeOptions,
} from "@tauri-apps/api/core";
import { productAction } from "./desktop-usage.js";
import type { NativeCommand } from "./native-command.js";
import type { ProductEvent } from "./product-event.js";

type Outcomes = Readonly<Record<string, ProductEvent>>;
const acknowledged: Readonly<Partial<Record<NativeCommand, Outcomes>>> = {
  project_command: {
    leave: "project_left",
    archive: "project_archived",
    restore: "project_restored",
    delete: "project_deleted",
    purge: "project_purged",
    "remove-source": "source_removed",
    "reset-source-remote": "source_remote_reset",
  },
  repository_command: {
    begin: "repository_auth_started",
    "cancel-authorization": "repository_auth_cancelled",
    bind: "repository_linked",
    unlink: "repository_unlinked",
    "request-access": "repository_access_requested",
    review: "repository_access_reviewed",
    clone: "repository_clone_started",
  },
  governance_command: {
    policy: "permissions_override_changed",
    inherit: "permissions_override_changed",
    "member-role": "member_role_changed",
    "remove-member": "member_removed",
    "request-access": "access_requested",
    activate: "permissions_migration_completed",
    "keep-skill-copies": "skill_local_copy_kept",
  },
  resource_command: {
    reveal: "resource_finder_opened",
    "retry-upload": "upload_retry_requested",
  },
  plugin_authorization: {
    cancel: "connector_consent_cancelled",
    revoke: "connector_revoked",
  },
};
const simple: Readonly<Partial<Record<NativeCommand, ProductEvent>>> = {
  open_editor: "resource_editor_opened",
  disconnect_project_source: "source_disconnected",
  export_bundle: "resource_bundle_exported",
  export_project: "project_exported",
  import_bundle: "resource_bundle_imported",
  sync_now: "sync_manual_requested",
  retry_uploads: "sync_retry_requested",
  rescan_project: "sync_retry_requested",
  start_source_sync: "sync_manual_requested",
};

export async function invoke<T>(
  command: NativeCommand,
  args?: InvokeArgs,
  options?: InvokeOptions,
): Promise<T> {
  const record = productAction();
  const fields =
    args && "action" in args
      ? args.action
      : args && "operation" in args
        ? args.operation
        : "";
  const action = typeof fields === "string" ? fields : "";
  const actions = Object.prototype.hasOwnProperty.call(acknowledged, command)
    ? acknowledged[command]
    : undefined;
  const success =
    actions && Object.prototype.hasOwnProperty.call(actions, action)
      ? actions[action]
      : Object.prototype.hasOwnProperty.call(simple, command)
        ? simple[command]
        : undefined;
  const result = await (options === undefined
    ? nativeInvoke<T>(command, args)
    : nativeInvoke<T>(command, args, options));
  if (success) record(success);
  if (
    command === "plugin_authorization" &&
    action === "approve" &&
    result &&
    typeof result === "object" &&
    "approved" in result &&
    result.approved === true
  )
    record("connector_authorized");
  return result;
}
