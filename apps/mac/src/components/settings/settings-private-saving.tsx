import { useEffect, useState } from "react";
import type { Project } from "../../types.js";
import { governanceCall } from "../access/project-permissions.js";
import { Switch } from "../ui/switch.js";

const hint = "settings-private-saving-hint";
const reasonId = "settings-private-saving-reason";

export function SettingsPrivateSaving({
  project,
  owner,
  online,
}: {
  project: Project;
  owner: boolean;
  online: boolean;
}) {
  const [saved, setSaved] = useState<boolean | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    setSaved(null);
    setError("");
  }, [project.id, project.privateSaving]);

  async function change(enabled: boolean) {
    setPending(true);
    setError("");
    try {
      const result = await governanceCall<{ privateSaving: boolean }>(
        "private-saving",
        { projectId: project.id, enabled },
      );
      setSaved(result.privateSaving);
    } catch (failure) {
      const message = (
        failure instanceof Error ? failure.message : String(failure)
      ).replace(/^\d{3}:\s*(?:[a-z_]+:\s*)?/, "");
      setError(message || "Couldn’t change Only me saves. Try again.");
    } finally {
      setPending(false);
    }
  }

  const reason = !owner
    ? "Only the project Owner can change this."
    : online
      ? ""
      : "You’re offline. Reconnect to change this.";
  return (
    <section
      className="settings-group settings-private-cloud"
      aria-label="Only me saves"
    >
      <div className="settings-row">
        <div>
          <h3>Allow Only me saves</h3>
          <p id={hint}>
            Members can save items in this project that only they can read.
            Turning this off stops new saves. Saved items stay with their
            authors.
          </p>
          {reason && <p id={reasonId}>{reason}</p>}
          {error && <p role="alert">{error}</p>}
        </div>
        <Switch
          aria-label="Allow Only me saves"
          aria-describedby={reason ? `${hint} ${reasonId}` : hint}
          checked={saved ?? project.privateSaving !== false}
          disabled={Boolean(reason) || pending}
          onChange={(event) => void change(event.currentTarget.checked)}
        />
      </div>
    </section>
  );
}
