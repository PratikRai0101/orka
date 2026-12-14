import { LoaderIcon, TimerOffIcon, UserPlusIcon } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { invoke } from "../platform/product-command.js";
import {
  onboardingEvents,
  useOnboardingStep,
} from "../platform/onboarding-events.js";
import { parseProjectInvite } from "../projects/project-invite.js";
import {
  OnboardingButton,
  OnboardingStepModal,
} from "../ui/onboarding/shell.js";
import {
  OnboardingToastSlot,
  useOnboardingToast,
} from "../ui/onboarding/toast.js";
import "./join.css";

type Preview =
  | {
      status: "available";
      projectName: string;
      invitedBy?: string;
      teammates?: number;
    }
  | { status: "unavailable"; invitedBy?: string }
  | { status: "unsupported" };

function readInvite(link: string) {
  try {
    return parseProjectInvite(link);
  } catch {
    return null;
  }
}

function previewInvite(invite: { token: string; serviceUrl?: string }) {
  return invoke<Preview>("invite_preview", invite).catch((): Preview => ({
    status: "unsupported",
  }));
}

export function JoinLink({
  link,
  service,
  onJoin,
  onClose,
}: {
  link: string;
  service?: string;
  onJoin: (invite: { token: string; serviceUrl?: string }) => Promise<boolean>;
  onClose: () => void;
}) {
  const toast = useOnboardingToast();
  const back = useRef<HTMLButtonElement>(null);
  const [invite] = useState(() => readInvite(link));
  const [preview, setPreview] = useState<Preview | null>(() =>
    invite ? null : { status: "unavailable" },
  );
  const [joining, setJoining] = useState(false);
  const live = useRef(true);
  const step = useOnboardingStep("join");
  useEffect(() => {
    live.current = true;
    if (invite)
      void previewInvite({
        token: invite.token,
        serviceUrl: invite.serviceUrl ?? service,
      }).then((found) => {
        if (live.current) setPreview(found);
      });
    return () => {
      live.current = false;
    };
  }, [invite, service]);
  const expired = preview?.status === "unavailable";
  useEffect(() => {
    if (expired) back.current?.focus();
  }, [expired]);
  if (!preview) return null;
  const name = preview.status === "available" ? preview.projectName : "";
  const join = () => {
    if (!invite || joining) return;
    onboardingEvents.control("join", "join");
    toast.clear("join");
    setJoining(true);
    void onJoin({
      token: invite.token,
      serviceUrl: invite.serviceUrl ?? service,
    }).then(async (joined) => {
      if (joined) {
        step.completed();
        onClose();
        return;
      }
      const found = await previewInvite({
        token: invite.token,
        serviceUrl: invite.serviceUrl ?? service,
      });
      if (!live.current) return;
      setJoining(false);
      if (found.status === "unavailable") return setPreview(found);
      toast.show({
        kind: "join",
        message: name ? `Couldn’t join ${name}.` : "Couldn’t join the project.",
        action: {
          label: "Try again",
          onClick: () => {
            onboardingEvents.control("join", "toast_action");
            join();
          },
        },
      });
    });
  };
  const cancel = () => {
    onboardingEvents.control("join", expired ? "expired_back" : "join_cancel");
    step.skipped();
    if (joining) void invoke("cancel_project_setup").catch(() => {});
    onClose();
  };
  if (expired)
    return (
      <OnboardingStepModal
        icon={TimerOffIcon}
        title="This invite has expired"
        body={`Ask ${preview.invitedBy || "your teammate"} for a new link.`}
        className="ob-join ob-join--expired"
        onClose={cancel}
      >
        <OnboardingButton wide ref={back} variant="primary" onClick={cancel}>
          Back to setup
        </OnboardingButton>
      </OnboardingStepModal>
    );
  const invited =
    preview.status === "available" && preview.invitedBy
      ? `${preview.invitedBy} invited you${
          preview.teammates
            ? ` · ${preview.teammates} ${preview.teammates === 1 ? "teammate" : "teammates"}`
            : ""
        }.\n`
      : "";
  return (
    <OnboardingStepModal
      icon={UserPlusIcon}
      title={name ? `Join ${name}?` : "Join this project?"}
      body={`${invited}Joining takes you to Connect agents.`}
      className="ob-join"
      onClose={cancel}
      fields={<OnboardingToastSlot />}
    >
      <OnboardingButton
        wide
        variant="primary"
        disabled={joining}
        className={joining ? "ob-join__busy" : undefined}
        onClick={join}
      >
        {joining ? (
          <>
            <LoaderIcon
              className="ob-spin ob-join__loader"
              size={12}
              strokeWidth={1.75}
              aria-hidden="true"
            />
            Joining
          </>
        ) : name ? (
          `Join ${name}`
        ) : (
          "Join"
        )}
      </OnboardingButton>
      <OnboardingButton wide variant="secondary" onClick={cancel}>
        Cancel
      </OnboardingButton>
    </OnboardingStepModal>
  );
}
