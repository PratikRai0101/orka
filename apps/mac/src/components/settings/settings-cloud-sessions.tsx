import { useCallback, useState } from "react";
import type { Snapshot } from "../../types.js";
import { invoke } from "../platform/product-command.js";
import { Button } from "../ui/button.js";
import { Switch } from "../ui/switch.js";
import { useSettingsQuery } from "./use-settings-query.js";

type Preference = { includeToolCalls: boolean };
type CloudPreference = Preference & { compactTeam: boolean };

export function SettingsCloudSessions({
  state,
  busy,
}: {
  state: Snapshot;
  busy: boolean;
}) {
  const user = state.user;
  const service = state.config?.apiUrl;
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState("");
  const load = useCallback(async () => {
    if (!user || !service) return null;
    const capabilities = await invoke<{
      cloudSessionPreferences?: number;
      teamCompactSessions?: number;
    }>("auth_capabilities", { apiUrl: service });
    if (capabilities.cloudSessionPreferences !== 1) return null;
    const saved = await invoke<Preference>("settings_command", {
      action: "cloud-session-preferences",
      context: { user, service },
    });
    return {
      ...saved,
      compactTeam: capabilities.teamCompactSessions === 1,
    } satisfies CloudPreference;
  }, [user, service]);
  const preference = useSettingsQuery(load);
  if (!preference.data && !preference.error) return null;

  async function save(includeToolCalls: boolean) {
    setSaveError("");
    setSaving(true);
    try {
      const result = await invoke<Preference>("settings_command", {
        action: "set-cloud-session-preferences",
        context: { user, service },
        input: { includeToolCalls },
      });
      preference.confirm({
        ...result,
        compactTeam: preference.data?.compactTeam ?? false,
      });
    } catch (failure) {
      setSaveError(String(failure));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="settings-row">
      <div>
        <h3>Include tool calls in future cloud session shares</h3>
        <p id="cloud-session-tools-description">
          Include tool calls and results in future Private Cloud
          {preference.data?.compactTeam ? " and team" : ""} session copies from
          this account. You can change the choice when sharing a selected item.
        </p>
        {(saveError || preference.error) && (
          <p role="alert">
            {saveError || preference.error}{" "}
            <Button size="sm" onClick={() => void preference.refresh()}>
              Try again
            </Button>
          </p>
        )}
      </div>
      <Switch
        aria-label="Include tool calls in future cloud session shares"
        aria-describedby="cloud-session-tools-description"
        checked={preference.data?.includeToolCalls ?? false}
        disabled={busy || preference.loading || saving || !preference.data}
        onChange={(event) => void save(event.currentTarget.checked)}
      />
    </div>
  );
}
