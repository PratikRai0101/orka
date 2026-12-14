import {
  CodeXmlIcon,
  EllipsisIcon,
  LayoutDashboardIcon,
  PenToolIcon,
  RocketIcon,
} from "lucide-react";
import React, { useEffect, useRef, useState } from "react";
import type { IconGlyph } from "../ui/icons.js";
import {
  OnboardingButton,
  OnboardingFooter,
  OnboardingShell,
  onboardingArt,
} from "../ui/onboarding/shell.js";
import {
  useOnboardingToast,
  useOnboardingToastKind,
} from "../ui/onboarding/toast.js";
import {
  onboardingEvents,
  useOnboardingStep,
} from "../platform/onboarding-events.js";
import type { OnboardingDetail } from "../platform/onboarding-vocabulary.js";
import { ProfileVisual } from "./intro-visuals.js";
import type { AccountProfile } from "./model.js";
import "./intro.css";

interface Option {
  value: string;
  label: string;
  width: number;
  detail: OnboardingDetail;
}
const roles: (Option & { icon: IconGlyph; strong?: boolean })[] = [
  {
    value: "engineering",
    label: "Developer",
    width: 67,
    detail: "developer",
    icon: CodeXmlIcon,
    strong: true,
  },
  {
    value: "design",
    label: "Designer",
    width: 59,
    detail: "designer",
    icon: PenToolIcon,
  },
  {
    value: "product",
    label: "Product",
    width: 52,
    detail: "product",
    icon: LayoutDashboardIcon,
  },
  {
    value: "founder",
    label: "Founder",
    width: 55,
    detail: "founder",
    icon: RocketIcon,
  },
  {
    value: "other",
    label: "Other",
    width: 37,
    detail: "other",
    icon: EllipsisIcon,
  },
];
const agents: (Option & { logo?: string })[] = [
  {
    value: "claude-code",
    label: "Claude Code",
    width: 86,
    detail: "claude_local",
    logo: "claude",
  },
  {
    value: "codex",
    label: "Codex",
    width: 43,
    detail: "codex_local",
    logo: "openai",
  },
  {
    value: "cursor",
    label: "Cursor",
    width: 46,
    detail: "cursor",
    logo: "cursor",
  },
  {
    value: "github-copilot",
    label: "GitHub Copilot",
    width: 97,
    detail: "copilot",
    logo: "github-copilot",
  },
  {
    value: "gemini-cli",
    label: "Gemini CLI",
    width: 72,
    detail: "gemini",
    logo: "gemini-cli",
  },
  {
    value: "windsurf",
    label: "Windsurf",
    width: 62,
    detail: "windsurf",
    logo: "windsurf",
  },
  {
    value: "cline",
    label: "Cline",
    width: 34,
    detail: "cline",
    logo: "cline",
  },
  {
    value: "opencode",
    label: "OpenCode",
    width: 72,
    detail: "opencode",
    logo: "opencode",
  },
  { value: "zed", label: "Zed", width: 26, detail: "zed", logo: "zed" },
  { value: "other", label: "Other", width: 38, detail: "other" },
];
const roleValue = (value?: string | null) =>
  roles.find(
    (role) =>
      role.label.toLowerCase() === value?.toLowerCase() || role.value === value,
  )?.value ?? "";
const known = (values?: string[] | null) =>
  (values ?? []).filter((value) =>
    agents.some((agent) => agent.value === value),
  );

export async function photoData(file: File): Promise<string> {
  if (!["image/png", "image/jpeg", "image/webp"].includes(file.type))
    throw new Error("Choose a PNG, JPEG, or WebP photo.");
  if (file.size > 10 * 1024 * 1024)
    throw new Error("Choose a photo smaller than 10 MB.");
  const source = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(new Error("Couldn’t read this photo."));
    reader.readAsDataURL(file);
  });
  const image = await new Promise<HTMLImageElement>((resolve, reject) => {
    const value = new Image();
    value.onload = () => resolve(value);
    value.onerror = () => reject(new Error("Couldn’t open this photo."));
    value.src = source;
  });
  if (!image.naturalWidth || !image.naturalHeight)
    throw new Error("Choose a valid photo.");
  const canvas = document.createElement("canvas");
  canvas.width = 256;
  canvas.height = 256;
  const context = canvas.getContext("2d");
  if (!context) throw new Error("Couldn’t prepare this photo.");
  const crop = Math.min(image.naturalWidth, image.naturalHeight);
  context.drawImage(
    image,
    (image.naturalWidth - crop) / 2,
    (image.naturalHeight - crop) / 2,
    crop,
    crop,
    0,
    0,
    256,
    256,
  );
  return canvas.toDataURL("image/png");
}
function Pills({
  label,
  width,
  hint,
  children,
}: {
  label: string;
  width: number;
  hint?: string;
  children: React.ReactNode;
}) {
  const id = React.useId();
  return (
    <div className="ob-field">
      <p className="ob-field__label" id={id}>
        <b style={{ width }}>{label}</b>
        {hint && <span>{hint}</span>}
      </p>
      <div className="ob-chips" role="group" aria-labelledby={id}>
        {children}
      </div>
    </div>
  );
}

export function ProfileStep({
  profile,
  ready,
  busy,
  onSave,
}: {
  profile: AccountProfile | null;
  ready: boolean;
  busy: boolean;
  onSave: (profile: AccountProfile) => Promise<boolean>;
}) {
  const [name, setName] = useState(profile?.displayName ?? "");
  const [role, setRole] = useState(roleValue(profile?.jobRole));
  const [chosen, setChosen] = useState(known(profile?.agents));
  const [company, setCompany] = useState(profile?.company ?? "");
  const [photo, setPhoto] = useState<string | null>(
    profile?.avatarData ?? null,
  );
  const [preparing, setPreparing] = useState(false);
  const file = useRef<HTMLInputElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const nameField = useRef<HTMLInputElement>(null);
  const dirty = useRef(false);
  const active = useRef(true);
  const toast = useOnboardingToast();
  const nameMissing = useOnboardingToastKind() === "name_missing";
  const step = useOnboardingStep("profile");
  useEffect(() => {
    active.current = true;
    heading.current?.focus();
    return () => {
      active.current = false;
    };
  }, []);
  useEffect(() => {
    if (profile && !dirty.current) {
      setName(profile.displayName);
      setRole(roleValue(profile.jobRole));
      setChosen(known(profile.agents));
      setCompany(profile.company ?? "");
      setPhoto(profile.avatarData ?? null);
    }
  }, [profile]);
  const edit = () => {
    dirty.current = true;
    toast.clear();
  };
  const waiting = busy || !ready || preparing;
  const outdated = ready && profile?.agentsSupported === false;
  const described = outdated || Boolean(role && chosen.length);
  const avatar = photo ?? profile?.avatarPreview ?? null;
  const submit = async () => {
    if (waiting || !described) return;
    if (!name.trim()) {
      toast.show({
        kind: "name_missing",
        message: "Enter your name.",
        sticky: true,
      });
      nameField.current?.focus();
      return;
    }
    toast.clear();
    onboardingEvents.control("profile", "continue");
    step.completeOnLeave();
    const saved = await onSave({
      displayName: name.trim(),
      jobRole: role,
      agents: chosen,
      company: company.trim(),
      avatarData: photo,
      avatarUrl: photo ? null : (profile?.avatarUrl ?? null),
    });
    if (saved) return;
    step.stay();
    if (active.current)
      toast.show({
        kind: "profile_save",
        message: "Couldn’t save your profile.",
        sticky: true,
        action: { label: "Try again", onClick: () => void submit() },
      });
  };
  return (
    <OnboardingShell
      dot={1}
      title="Who are you?"
      titleRef={heading}
      headline={"Your profile,\non every project"}
      visual={<ProfileVisual />}
      frame="profile"
      footer={
        <OnboardingFooter
          note={
            outdated
              ? "This server needs an update to save your role and agents."
              : undefined
          }
        >
          <OnboardingButton
            type="submit"
            form="ob-profile"
            variant="primary"
            disabled={waiting || !described}
            aria-disabled={!name.trim() || undefined}
            className={name.trim() ? "" : "ob-button--dimmed"}
          >
            Choose setup
          </OnboardingButton>
        </OnboardingFooter>
      }
    >
      <form
        id="ob-profile"
        className="ob-profile"
        noValidate
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <div className="ob-profile__photo">
          {avatar ? (
            <img src={avatar} width={56} height={56} alt="" />
          ) : (
            <span className="ob-profile__blank" />
          )}
          <button
            type="button"
            className="ob-profile__pick"
            disabled={waiting}
            onClick={() => {
              onboardingEvents.control("profile", "photo");
              file.current?.click();
            }}
          >
            <span style={{ width: avatar ? 81 : 60 }}>
              {avatar ? "Change photo" : "Add photo"}
            </span>
          </button>
          <input
            ref={file}
            className="sr-only"
            type="file"
            accept="image/png,image/jpeg,image/webp"
            tabIndex={-1}
            aria-label="Upload profile photo"
            disabled={waiting}
            onChange={(event) => {
              const selected = event.target.files?.[0];
              event.target.value = "";
              if (!selected) return;
              toast.clear();
              setPreparing(true);
              void photoData(selected)
                .then((value) => {
                  if (!active.current) return;
                  dirty.current = true;
                  setPhoto(value);
                })
                .catch((problem: unknown) => {
                  if (active.current)
                    toast.show({
                      kind: "other",
                      message:
                        problem instanceof Error
                          ? problem.message
                          : "Couldn’t read this photo.",
                    });
                })
                .finally(() => {
                  if (active.current) setPreparing(false);
                });
            }}
          />
        </div>
        <div className="ob-profile__fields">
          <div className="ob-field">
            <label className="ob-field__label" htmlFor="ob-profile-name">
              Name
            </label>
            <input
              ref={nameField}
              id="ob-profile-name"
              className="ob-input"
              placeholder="Your name"
              maxLength={80}
              autoComplete="name"
              aria-required="true"
              aria-invalid={nameMissing || undefined}
              value={name}
              onChange={(event) => {
                edit();
                setName(event.target.value);
              }}
            />
          </div>
          <Pills label="Role" width={29}>
            {roles.map(
              ({ value, label, width, detail, icon: Glyph, strong }) => (
                <button
                  key={value}
                  type="button"
                  className="ob-chip"
                  aria-pressed={role === value}
                  onClick={() => {
                    edit();
                    setRole(value);
                    onboardingEvents.control("profile", "role", detail);
                  }}
                >
                  <Glyph
                    className={strong ? "ob-chip__icon--strong" : undefined}
                    size={16}
                    strokeWidth={1.75}
                    aria-hidden="true"
                  />
                  <span style={{ width }}>{label}</span>
                </button>
              ),
            )}
          </Pills>
          <Pills
            label="Agents you use"
            width={102}
            hint="Choose all that apply"
          >
            {agents.map(({ value, label, width, detail, logo }) => (
              <button
                key={value}
                type="button"
                className="ob-chip ob-chip--agent"
                aria-pressed={chosen.includes(value)}
                onClick={() => {
                  edit();
                  setChosen((current) =>
                    current.includes(value)
                      ? current.filter((agent) => agent !== value)
                      : [...current, value],
                  );
                  onboardingEvents.control("profile", "agent_chip", detail);
                }}
              >
                {logo ? (
                  <img
                    src={onboardingArt(`agents/${logo}.svg`)}
                    width={16}
                    height={16}
                    alt=""
                  />
                ) : (
                  <EllipsisIcon
                    size={16}
                    strokeWidth={1.75}
                    aria-hidden="true"
                  />
                )}
                <span style={{ width }}>{label}</span>
              </button>
            ))}
          </Pills>
          <div className="ob-field">
            <label className="ob-field__label" htmlFor="ob-profile-company">
              <b style={{ width: 63 }}>Company</b>
              <span>Optional</span>
            </label>
            <input
              id="ob-profile-company"
              className="ob-input ob-input--strong"
              placeholder="Company name"
              maxLength={80}
              autoComplete="organization"
              value={company}
              onChange={(event) => {
                edit();
                setCompany(event.target.value);
              }}
            />
          </div>
        </div>
        {(preparing || busy) && (
          <span className="sr-only" role="status">
            {preparing ? "Preparing your profile photo" : "Saving your profile"}
          </span>
        )}
      </form>
    </OnboardingShell>
  );
}
