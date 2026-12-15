import { createContext, type ReactNode, type Ref } from "react";
import type { Snapshot } from "../../types.js";

export const RevertInFlight = createContext<
  (reverting: boolean, succeeded?: boolean) => void
>(() => undefined);

export interface SettingsEditor {
  dirty: boolean;
  save: () => Promise<true | string>;
  pendingSave?: boolean;
  draftText?: () => string;
  discard: () => void;
}
export const settingsScope = (state: Snapshot, projectId = "") =>
  JSON.stringify([state.profile, state.user, state.config?.apiUrl, projectId]);

export function SettingsHeading({
  title,
  description,
  action,
  headingRef,
}: {
  title: string;
  description?: string;
  action?: ReactNode;
  headingRef?: Ref<HTMLHeadingElement>;
}) {
  return (
    <div className="settings-heading">
      <div>
        <h2 ref={headingRef} tabIndex={-1}>
          {title}
        </h2>
        {description && <p>{description}</p>}
      </div>
      {action}
    </div>
  );
}
