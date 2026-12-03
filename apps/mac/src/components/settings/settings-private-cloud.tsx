import { useCallback, useState } from "react";
import type { Snapshot } from "../../types.js";
import { invoke } from "../platform/product-command.js";
import { Button } from "../ui/button.js";
import { Switch } from "../ui/switch.js";
import { useSettingsQuery } from "./use-settings-query.js";

type Preference = { allowMcpRead: boolean };
type BulkResult = {
  saved: number;
  skipped: number;
  failed: number;
  scanErrors: number;
};

export function SettingsPrivateCloud({ state }: { state: Snapshot }) {
  const user = state.user;
  const service = state.config?.apiUrl;
  const [showBulk, setShowBulk] = useState(false);
  const [pending, setPending] = useState<"access" | "save" | null>(null);
  const [error, setError] = useState("");
  const [result, setResult] = useState<BulkResult | null>(null);
  const load = useCallback(async () => {
    if (!user || !service) return null;
    const caps = await invoke<{ privateCloudBulk?: number }>(
      "auth_capabilities",
      {
        apiUrl: service,
      },
    );
    if (caps.privateCloudBulk !== 1) return null;
    return invoke<Preference>("settings_command", {
      action: "private-cloud-settings",
      context: { user, service },
    });
  }, [user, service]);
  const preference = useSettingsQuery(load);
  if (!preference.data && !preference.error) return null;

  async function changeAccess(allowMcpRead: boolean) {
    setPending("access");
    setError("");
    try {
      preference.confirm(
        await invoke<Preference>("settings_command", {
          action: "set-private-mcp-access",
          context: { user, service },
          input: { allowMcpRead },
        }),
      );
    } catch (failure) {
      setError(String(failure));
    } finally {
      setPending(null);
    }
  }

  async function saveAll() {
    setPending("save");
    setError("");
    setResult(null);
    try {
      setResult(
        await invoke<BulkResult>("settings_command", {
          action: "save-all-private-cloud",
          context: { user, service },
        }),
      );
    } catch (failure) {
      setError(String(failure));
    } finally {
      setPending(null);
    }
  }

  return (
    <section
      className="settings-group settings-private-cloud"
      aria-label="Private Cloud"
    >
      <div className="settings-row">
        <div>
          <h3>Save all to Private Cloud</h3>
          <p id="private-cloud-bulk-hint">
            Make a one-time copy of your eligible items from projects connected
            to this Mac.
          </p>
        </div>
        <Switch
          aria-label="Save all to Private Cloud"
          aria-describedby="private-cloud-bulk-hint"
          aria-controls="private-cloud-bulk-options"
          checked={showBulk}
          disabled={!preference.data || pending !== null}
          onChange={(event) => setShowBulk(event.currentTarget.checked)}
        />
      </div>
      {preference.error && (
        <div className="settings-row">
          <p role="alert">Couldn’t load Private Cloud settings.</p>
          <Button onClick={() => void preference.refresh()}>Try again</Button>
        </div>
      )}
      {showBulk && preference.data && (
        <div
          id="private-cloud-bulk-options"
          className="settings-private-cloud-options"
        >
          <div className="settings-row">
            <div>
              <h3>Allow read-only access via MCP</h3>
              <p id="private-cloud-mcp-hint">
                Applies to all your Private Cloud copies. Each agent still needs
                your approval.
              </p>
            </div>
            <Switch
              aria-label="Allow read-only access via MCP"
              aria-describedby="private-cloud-mcp-hint"
              checked={preference.data.allowMcpRead}
              disabled={pending !== null}
              onChange={(event) =>
                void changeAccess(event.currentTarget.checked)
              }
            />
          </div>
          <div className="settings-row">
            <div>
              <p>
                Save your sessions, skills, memories, plans, and instructions.
                Existing cloud copies are kept.
              </p>
              {result && (
                <p role="status">
                  {result.saved} saved · {result.skipped} skipped ·{" "}
                  {result.failed} could not be saved
                  {result.scanErrors > 0
                    ? " · Some folders could not be scanned"
                    : ""}
                </p>
              )}
              {error && <p role="alert">{error}</p>}
            </div>
            <Button
              variant="primary"
              disabled={pending !== null}
              onClick={() => void saveAll()}
            >
              {pending === "save" ? "Saving…" : "Save all"}
            </Button>
          </div>
        </div>
      )}
    </section>
  );
}
