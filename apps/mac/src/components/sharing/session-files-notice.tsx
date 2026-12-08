import { useState } from "react";
import { invoke } from "../platform/product-command.js";
import { Button } from "../ui/button.js";
import { Modal } from "../ui/modal.js";

export function SessionFilesNotice({
  user,
  service,
}: {
  user: string;
  service: string;
}) {
  const [dismissed, setDismissed] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string>();
  if (dismissed) return null;

  async function acknowledge() {
    setSaving(true);
    setError(undefined);
    try {
      await invoke("settings_command", {
        action: "acknowledge-session-files-notice",
        context: { user, service },
      });
      setDismissed(true);
    } catch {
      setError("Couldn’t save your acknowledgment. Try again.");
    } finally {
      setSaving(false);
    }
  }

  return (
    <Modal
      title="File paths in automatic sharing"
      size="compact"
      closeButton={false}
      dismissOnBackdrop={false}
      onClose={() => {
        if (!saving) setDismissed(true);
      }}
      error={error}
      fullWidthError
      footer={
        <>
          <Button
            size="sm"
            disabled={saving}
            onClick={() => setDismissed(true)}
          >
            Later
          </Button>
          <Button
            size="sm"
            variant="primary"
            disabled={saving}
            onClick={() => void acknowledge()}
          >
            Got it
          </Button>
        </>
      }
    >
      <p>
        Automatic session sharing will include project-relative file paths that
        teammates can see. Conversation sync continues while this notice is
        pending.
      </p>
    </Modal>
  );
}
