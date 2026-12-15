import {
  BookOpenIcon,
  ListTodoIcon,
  MessagesSquareIcon,
  ZapIcon,
} from "lucide-react";
import { type IconGlyph } from "../ui/icons.js";
import { useId } from "react";
import type { ProjectSharing } from "../../types.js";
import { Icon } from "../ui/icon.js";
import { PermissionSelect } from "../access/permission-select.js";

export const defaultSharing: ProjectSharing = {
  memory: true,
  skill: true,
  session: false,
  plan: false,
};

export function SharingModeSelect({
  label,
  enabled,
  disabled,
  onChange,
}: {
  label: string;
  enabled: boolean;
  disabled: boolean;
  onChange: (enabled: boolean) => void;
}) {
  return (
    <PermissionSelect
      label={`${label} sharing`}
      value={enabled ? "automatic" : "selected"}
      disabled={disabled}
      options={[
        { value: "automatic", label: "Share automatically" },
        { value: "selected", label: "Only when asked" },
      ]}
      onChange={(value) => onChange(value === "automatic")}
    />
  );
}

export const legacySharing: ProjectSharing = {
  memory: true,
  skill: true,
  session: true,
  plan: true,
};

export const sharingChoices: {
  key: keyof ProjectSharing;
  label: string;
  icon: IconGlyph;
}[] = [
  { key: "memory", label: "Memories", icon: BookOpenIcon },
  { key: "session", label: "Sessions", icon: MessagesSquareIcon },
  { key: "plan", label: "Plans", icon: ListTodoIcon },
  { key: "skill", label: "Skills", icon: ZapIcon },
];

export function ProjectSharingChoices({
  value,
  disabled,
  onChange,
  context = "setup",
}: {
  value: ProjectSharing;
  disabled: boolean;
  onChange: (value: ProjectSharing, kind: keyof ProjectSharing) => void;
  context?: "setup" | "settings";
}) {
  const id = useId();
  return (
    <fieldset
      className="project-sharing"
      disabled={disabled}
      aria-label={context === "settings" ? "Share from this Mac" : undefined}
      aria-describedby={context === "setup" ? `${id}-help` : undefined}
    >
      {context === "setup" && <legend>Share from this Mac</legend>}
      {context === "setup" && (
        <p id={`${id}-help`} className="project-sharing-help">
          Share individual snapshots from an item’s menu or with the Thencee
          plugin.
        </p>
      )}
      <div className="project-sharing-choices">
        {sharingChoices.map(({ key, label, icon }) => (
          <div
            className={`project-sharing-choice${context === "settings" ? " project-sharing-choice--switch" : ""}`}
            data-sharing-kind={key}
            key={key}
          >
            {context === "settings" && (
              <Icon icon={icon} className="project-sharing-icon" />
            )}
            <span className="project-sharing-copy">
              <strong>{label}</strong>
            </span>
            <SharingModeSelect
              label={label}
              enabled={value[key]}
              disabled={disabled}
              onChange={(enabled) =>
                onChange({ ...value, [key]: enabled }, key)
              }
            />
          </div>
        ))}
      </div>
      {context === "setup" && !sharingChoices.some(({ key }) => value[key]) && (
        <p
          className="project-sharing-help project-sharing-summary"
          role="status"
        >
          Automatic sharing is off. Only snapshots you explicitly share from
          Thencee or through the plugin will be sent.
        </p>
      )}
    </fieldset>
  );
}
