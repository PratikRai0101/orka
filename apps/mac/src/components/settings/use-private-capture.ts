import { useState } from "react";
import { invoke } from "../platform/product-command.js";
import { useWorkspaceQuery } from "../platform/use-workspace-query.js";

type CaptureKind = "session" | "skill" | "memory";
type Preference = {
  captureItems: boolean;
  captureKinds: CaptureKind[];
  captureNoticeAt: string | null;
};
type Update = Partial<Pick<Preference, "captureItems" | "captureKinds">> & {
  noticeSeen?: true;
};

export function usePrivateCapture(
  user?: string | null,
  service?: string | null,
  online?: boolean,
) {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const load = async () => {
    if (!user || !service) return null;
    return invoke<Preference | null>("settings_command", {
      action: "private-capture-settings",
      context: { user, service },
    });
  };
  const preference = useWorkspaceQuery(
    ["private-capture"],
    load,
    null,
    String(online),
  );

  async function update(input: Update) {
    setPending(true);
    setError("");
    try {
      const saved = await invoke<Preference | null>("settings_command", {
        action: "set-private-capture",
        context: { user, service },
        input,
      });
      if (!saved) throw new Error("Automatic Only me saving is unavailable.");
      preference.confirm(saved);
      return true;
    } catch {
      setError("Couldn’t save your Only me settings. Try again.");
      return false;
    } finally {
      setPending(false);
    }
  }

  return { data: preference.data, pending, error, update };
}
