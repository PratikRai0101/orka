import { useId, useRef, useState, type FormEvent } from "react";
import { createRequestId } from "../../lib/request-id.js";
import { Button } from "../ui/button.js";
import { Field } from "../ui/field.js";
import { Icon } from "../ui/icon.js";
import { Modal } from "../ui/modal.js";
import { Textarea } from "../ui/textarea.js";
import { TextField } from "../ui/text-field.js";
import { InboxDestinationIcon } from "./inbox-icons.js";
import {
  inboxFailure,
  useSendInboxMessage,
  type InboxAccount,
  type InboxDestinations,
} from "./use-inbox.js";

const PRIVATE = "private";

export function InboxComposer({
  account,
  destinations,
  onClose,
  onSent,
}: {
  account: InboxAccount;
  destinations: InboxDestinations;
  onClose: () => void;
  onSent: () => void;
}) {
  const destinationId = useId();
  const formId = useId();
  const [destination, setDestination] = useState("");
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const attempted = useRef<{ payload: string; id: string } | null>(null);
  const submitting = useRef(false);
  const mutation = useSendInboxMessage(account);
  const canSend =
    Boolean(title.trim() && body.trim()) &&
    (destination === PRIVATE
      ? destinations.privateAvailable
      : destinations.projects.some((project) => project.id === destination));
  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!canSend || submitting.current) return;
    const draft = {
      projectId: destination === PRIVATE ? undefined : destination,
      title: title.trim(),
      body: body.trim(),
    };
    const payload = JSON.stringify(draft);
    if (attempted.current?.payload !== payload)
      attempted.current = { payload, id: createRequestId() };
    submitting.current = true;
    try {
      await mutation.mutateAsync({ ...draft, id: attempted.current.id });
      onSent();
    } catch {
      // Mutation state carries the failure and the request ID is kept for retry.
    } finally {
      submitting.current = false;
    }
  };
  const close = () => {
    if (!submitting.current) onClose();
  };
  const sendError = mutation.isError
    ? inboxFailure(mutation.error, "unavailable")
      ? "This destination is no longer available."
      : "Couldn’t confirm delivery. Retry to check this message."
    : undefined;
  const edit = (change: (value: string) => void, value: string) => {
    if (mutation.isError) mutation.reset();
    change(value);
  };
  return (
    <Modal
      title="New message"
      onClose={close}
      closeDisabled={mutation.isPending}
      error={sendError}
      fullWidthError
      footer={
        <>
          <Button size="sm" onClick={close} disabled={mutation.isPending}>
            Cancel
          </Button>
          <Button
            size="sm"
            variant="primary"
            form={formId}
            type="submit"
            disabled={!canSend || mutation.isPending}
          >
            {mutation.isPending ? "Sending…" : "Send message"}
          </Button>
        </>
      }
    >
      <form
        id={formId}
        className="inbox-compose"
        onSubmit={(event) => void submit(event)}
      >
        <Field
          id={destinationId}
          label="Destination"
          disabled={mutation.isPending}
        >
          <select
            id={destinationId}
            className="ui-field__input inbox-destination"
            value={destination}
            required
            disabled={mutation.isPending}
            onChange={(event) => edit(setDestination, event.target.value)}
          >
            <option value="" disabled>
              Choose a destination
            </option>
            {destinations.privateAvailable && (
              <option value={PRIVATE}>Private Cloud</option>
            )}
            {destinations.projects.map((project) => (
              <option key={project.id} value={project.id}>
                Team · {project.name}
              </option>
            ))}
          </select>
          <Icon
            icon={InboxDestinationIcon}
            size="sm"
            className="inbox-destination-chevron"
          />
        </Field>
        <TextField
          label="Title"
          value={title}
          maxLength={160}
          required
          disabled={mutation.isPending}
          onChange={(event) => edit(setTitle, event.target.value)}
        />
        <Textarea
          label="Message"
          value={body}
          maxLength={8000}
          required
          disabled={mutation.isPending}
          onChange={(event) => edit(setBody, event.target.value)}
        />
      </form>
    </Modal>
  );
}
