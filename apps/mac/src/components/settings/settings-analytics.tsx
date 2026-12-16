import { useCallback, useState } from "react";
import type { Snapshot } from "../../types.js";
import { invoke } from "../platform/product-command.js";
import { Button } from "../ui/button.js";
import { Switch } from "../ui/switch.js";
import { useSettingsQuery } from "./use-settings-query.js";

type Preference = { analyticsOptOut: boolean };

export function SettingsAnalytics({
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
    const capabilities = await invoke<{ accountPreferences?: number }>(
      "auth_capabilities",
      { apiUrl: service },
    ).catch(() => null);
    if (capabilities?.accountPreferences !== 1) return null;
    return invoke<Preference>("settings_command", {
      action: "analytics-preference",
      context: { user, service },
    });
  }, [user, service]);
  const preference = useSettingsQuery(load);
  if (!preference.data && !preference.error) return null;

  async function save(share: boolean) {
    setSaveError("");
    setSaving(true);
    try {
      preference.confirm(
        await invoke<Preference>("settings_command", {
          action: "set-analytics-preference",
          context: { user, service },
          input: { analyticsOptOut: !share },
        }),
      );
    } catch (failure) {
      setSaveError(String(failure));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="settings-row">
      <div>
        <h3>Share usage analytics</h3>
        <p id="usage-analytics-description">
          Sends events about which Thencee features you use, linked to your
          account. Operational counts stay in Thencee’s own database either way.
        </p>
        {(saveError || preference.error) && (
          <p role="alert">
            {saveError || preference.error}{" "}
            <Button
              size="sm"
              onClick={() => {
                setSaveError("");
                void preference.refresh();
              }}
            >
              Try again
            </Button>
          </p>
        )}
      </div>
      <Switch
        aria-label="Share usage analytics"
        aria-describedby="usage-analytics-description"
        checked={preference.data ? !preference.data.analyticsOptOut : false}
        disabled={busy || preference.loading || saving || !preference.data}
        onChange={(event) => void save(event.currentTarget.checked)}
      />
    </div>
  );
}
