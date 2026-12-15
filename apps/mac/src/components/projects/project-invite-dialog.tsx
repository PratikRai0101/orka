import { productAction } from "../platform/desktop-usage.js";
import { MailIcon } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { invoke } from "../platform/product-command.js";
import { Button } from "../ui/button.js";
import { Modal } from "../ui/modal.js";
import { TextField } from "../ui/text-field.js";
import { SegmentedControl } from "../ui/segmented-control.js";
import { PermissionSelect } from "../access/permission-select.js";
import type { KnowledgeRole } from "../../types.js";

const roleChoices: { value: KnowledgeRole; label: string }[] = [
  { value: "contributor", label: "Contributor: can publish to the team" },
  { value: "consumer", label: "Consumer: reads, and posts in the Inbox" },
];

export function ProjectInviteDialog({
  title = "Invite member",
  projectId,
  projectName,
  knowledgeRoles = false,
  onClose,
  onCloseAutoFocus,
  onDelivery,
}: {
  title?: string;
  projectId: string;
  projectName: string;
  knowledgeRoles?: boolean;
  onClose: () => void;
  onCloseAutoFocus?: (event: Event) => void;
  onDelivery?: (email: string, delivered: boolean) => void;
}) {
  const [emailAvailable, setEmailAvailable] = useState<boolean | null>(null);
  const [serviceOffersRoles, setServiceOffersRoles] = useState(false);
  const rolesOffered = knowledgeRoles || serviceOffersRoles;
  const [role, setRole] = useState<KnowledgeRole | "">("");
  const [mode, setMode] = useState<"email" | "link">("email");
  const formId = useId();
  const [email, setEmail] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const [joiningLink, setJoiningLink] = useState("");
  const inFlight = useRef(false);
  useEffect(() => {
    let active = true;
    void invoke<{ email: boolean; knowledgeRoles?: boolean }>("cloud_action", {
      action: "invite-capabilities",
      input: {},
    })
      .then((capabilities) => {
        if (!active) return;
        setEmailAvailable(capabilities.email);
        setServiceOffersRoles(capabilities.knowledgeRoles === true);
        if (!capabilities.email) setMode("link");
      })
      .catch(() => {
        if (!active) return;
        setEmailAvailable(false);
        setMode("link");
        setError(
          "Couldn’t check email delivery. You can still create an invite link.",
        );
      });
    return () => {
      active = false;
    };
  }, []);

  const submit = async () => {
    if (inFlight.current || emailAvailable === null || (rolesOffered && !role))
      return;
    const record = productAction();
    inFlight.current = true;
    setBusy(true);
    setError("");
    setMessage("");
    try {
      if (mode === "email") {
        const result = await invoke<{ sent: boolean; email: string }>(
          "cloud_action",
          {
            action: "invite",
            input: {
              projectId,
              email: email.trim().toLowerCase(),
              ...(role && { knowledgeRole: role }),
            },
          },
        );
        if (!result.sent)
          throw new Error("Email invites are unavailable. Use an invite link.");
        record("invite_email_sent");
        onDelivery?.(result.email, true);
        setMessage(`Invite sent to ${result.email}.`);
        setEmail("");
        setRole("");
      } else {
        let link = joiningLink;
        if (!link) {
          const result = await invoke<{ token: string; url?: string }>(
            "cloud_action",
            {
              action: "invite",
              input: { projectId, ...(role && { knowledgeRole: role }) },
            },
          );
          link = result.url ?? `orka://join/${result.token}`;
          record("invite_link_created");
          setJoiningLink(link);
        }
        await navigator.clipboard.writeText(link);
        record("invite_link_copied");
        setMessage("Link copied.");
      }
    } catch (cause) {
      if (mode === "email") record("invite_email_failed");
      if (mode === "email" && String(cause).startsWith("503:"))
        onDelivery?.(email.trim().toLowerCase(), false);
      setError(String(cause).replace(/^Error:\s*/, ""));
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  };

  const roleField = rolesOffered && (
    <div className="ui-field ui-field--md project-invite-role">
      <span className="ui-field__label">Role</span>
      <PermissionSelect
        label="Role"
        required
        value={role}
        valueLabel={roleChoices.find((choice) => choice.value === role)?.label}
        placeholder="Choose a role"
        options={roleChoices}
        disabled={busy}
        onChange={(value) => {
          setRole(value);
          setJoiningLink("");
          setError("");
          setMessage("");
        }}
      />
    </div>
  );

  return (
    <Modal
      title={title}
      size="wide"
      className="create-project-modal"
      closeLabel={`Close ${title.toLowerCase()}`}
      closeDisabled={busy}
      footer={
        <>
          <Button
            size="sm"
            variant="tertiary"
            disabled={busy}
            onClick={onClose}
          >
            Done
          </Button>
          <Button
            size="sm"
            type="submit"
            form={formId}
            variant="primary"
            disabled={
              busy ||
              emailAvailable === null ||
              (rolesOffered && !role) ||
              (mode === "email" && !email.trim())
            }
          >
            {busy
              ? mode === "email"
                ? "Sending…"
                : "Copying…"
              : mode === "email"
                ? "Send invite"
                : "Copy invite link"}
          </Button>
        </>
      }
      onCloseAutoFocus={onCloseAutoFocus}
      onClose={() => {
        if (!inFlight.current) onClose();
      }}
    >
      <form
        id={formId}
        className="create-project-form"
        aria-busy={busy}
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <div className="create-project-fields">
          <p>Invite a teammate to {projectName}.</p>
          {emailAvailable && (
            <SegmentedControl
              label="Invite method"
              value={mode}
              options={[
                { value: "email", label: "Email" },
                { value: "link", label: "Link" },
              ]}
              disabled={busy}
              onChange={(value) => {
                setMode(value);
                setError("");
                setMessage("");
              }}
            />
          )}
          {emailAvailable === null ? (
            <p role="status">Checking invite options…</p>
          ) : mode === "email" ? (
            <>
              <TextField
                label="Email address"
                icon={MailIcon}
                type="email"
                autoFocus
                required
                maxLength={254}
                autoComplete="email"
                placeholder="teammate@example.com"
                value={email}
                disabled={busy}
                onChange={(event) => setEmail(event.target.value)}
                hint="They’ll sign in with this address. Expires in 24 hours."
              />
              {roleField}
            </>
          ) : (
            <>
              <p>
                {emailAvailable
                  ? "Anyone with the link can join once. Expires in 24 hours."
                  : "Email is unavailable. Share a one-use link that expires in 24 hours."}
              </p>
              {roleField}
              {joiningLink && (
                <TextField
                  label="Invite link"
                  value={joiningLink}
                  readOnly
                  onFocus={(event) => event.target.select()}
                />
              )}
            </>
          )}
          {message && <p role="status">{message}</p>}
          {error && <p role="alert">{error}</p>}
        </div>
      </form>
    </Modal>
  );
}
