import { useState } from "react";
import { usePrivateCapture } from "./use-private-capture.js";
import { Button } from "../ui/button.js";
import { Modal } from "../ui/modal.js";

export function PrivateCaptureNotice({
  user,
  service,
  online,
}: {
  user: string;
  service: string;
  online?: boolean;
}) {
  const [dismissed, setDismissed] = useState(false);
  const { data, pending, error, update } = usePrivateCapture(
    user,
    service,
    online,
  );
  if (dismissed || data?.captureItems !== true || data.captureNoticeAt)
    return null;

  async function choose(enabled: boolean) {
    if (await update({ captureItems: enabled, noticeSeen: true })) {
      setDismissed(true);
    }
  }

  return (
    <Modal
      title="Save Only me items automatically"
      size="compact"
      closeButton={false}
      dismissOnBackdrop={false}
      onClose={() => {
        if (!pending) setDismissed(true);
      }}
      error={error || undefined}
      fullWidthError
      footer={
        <>
          <Button
            size="sm"
            disabled={pending}
            onClick={() => void choose(false)}
          >
            Keep off
          </Button>
          <Button
            size="sm"
            variant="primary"
            disabled={pending}
            onClick={() => void choose(true)}
          >
            Save automatically
          </Button>
        </>
      }
    >
      <p>
        Thencee can save your unshared sessions, skills, and memories as Only me
        in connected projects. It saves sessions as readable conversations and
        leaves out tool details. Change this anytime in Settings.
      </p>
    </Modal>
  );
}
