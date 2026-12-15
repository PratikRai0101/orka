import {
  BookPlusIcon,
  CheckIcon,
  FolderIcon,
  FolderLockIcon,
  FolderPlusIcon,
  FolderSearchIcon,
  FolderXIcon,
  LoaderIcon,
  ShieldAlertIcon,
  TelescopeIcon,
} from "lucide-react";
import React, { useEffect, useId, useRef, useState } from "react";
import {
  countBucket,
  onboardingEvents,
  useOnboardingStep,
} from "../platform/onboarding-events.js";
import type { IconGlyph } from "../ui/icons.js";
import {
  OnboardingButton,
  OnboardingFooter,
  OnboardingShell,
  OnboardingStepModal,
  OnboardingWindow,
  onboardingArt,
} from "../ui/onboarding/shell.js";
import { useOnboardingToast } from "../ui/onboarding/toast.js";
import {
  projectLine,
  type DiscoveredProject,
  type OnboardingStep,
} from "./model.js";
import "./projects.css";

export type FolderProblem = "name" | "place" | "exists" | "other";
export type CreateOutcome = "created" | "closed" | FolderProblem;

function folderName(path: string) {
  const parts = path.split("/").filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

export function ProjectsVisual() {
  return (
    <OnboardingWindow title="Projects" className="ob-folders">
      <div className="ob-folders__body">
        {[0, 1, 2, 3, 4, 5].map((index) => (
          <div key={index}>
            <span>
              <FolderIcon size={16} strokeWidth={1.75} />
            </span>
            <p>
              <i />
              <i />
            </p>
          </div>
        ))}
      </div>
    </OnboardingWindow>
  );
}

function State({
  icon: Glyph,
  size = 22,
  stroke = 1.75,
  loading,
  title,
  line,
  narrow,
  stacked,
  children,
}: {
  icon: IconGlyph;
  size?: number;
  stroke?: number;
  loading?: boolean;
  title: string;
  line: string;
  narrow?: boolean;
  stacked?: boolean;
  children?: React.ReactNode;
}) {
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    if (document.activeElement === document.body) heading.current?.focus();
  }, [title]);
  return (
    <div className="ob-projects__state" role={loading ? "status" : undefined}>
      <div className="ob-projects__lead">
        <span
          className={`ob-tile${loading ? " ob-tile--loading" : ""}`}
          aria-hidden="true"
        >
          <Glyph
            size={size}
            strokeWidth={stroke}
            className={loading ? "ob-spin" : undefined}
          />
        </span>
        <div className="ob-projects__text">
          <h3 ref={heading} tabIndex={-1}>
            {title}
          </h3>
          <p style={narrow ? { width: 277 } : undefined}>{line}</p>
        </div>
      </div>
      {children && (
        <div
          className={`ob-projects__actions${stacked ? " ob-projects__actions--stacked" : ""}`}
        >
          {children}
        </div>
      )}
    </div>
  );
}

function Label({ width, children }: { width: number; children: string }) {
  return <span style={{ width }}>{children}</span>;
}

function CreateDialog({
  name,
  place,
  busy,
  onName,
  onPlace,
  onCreate,
  onClose,
}: {
  name: string;
  place: string;
  busy: boolean;
  onName: (value: string) => void;
  onPlace: () => void;
  onCreate: () => void;
  onClose: () => void;
}) {
  const id = useId();
  return (
    <OnboardingStepModal
      icon={FolderPlusIcon}
      title="Create a project"
      body={
        "Thencee makes this folder on your Mac\nand names the project after it."
      }
      className="ob-create"
      busy={busy}
      onClose={onClose}
      fields={
        <form
          id={`${id}-form`}
          className="ob-create__fields"
          onSubmit={(event) => {
            event.preventDefault();
            if (name.trim() && place) onCreate();
          }}
        >
          <div className="ob-create__field">
            <label htmlFor={`${id}-name`}>Name</label>
            <input
              id={`${id}-name`}
              value={name}
              maxLength={255}
              autoComplete="off"
              autoCapitalize="off"
              autoCorrect="off"
              spellCheck={false}
              onChange={(event) => onName(event.target.value)}
            />
          </div>
          <div className="ob-create__field">
            <span id={`${id}-where`}>Where</span>
            <button
              type="button"
              aria-labelledby={`${id}-where ${id}-place`}
              id={`${id}-place`}
              className="ob-create__place"
              title={place}
              disabled={busy}
              onClick={onPlace}
            >
              {folderName(place)}
            </button>
          </div>
        </form>
      }
    >
      <OnboardingButton
        wide
        type="submit"
        form={`${id}-form`}
        variant="primary"
        disabled={busy || !name.trim() || !place}
      >
        Create
      </OnboardingButton>
      <OnboardingButton
        wide
        variant="secondary"
        disabled={busy}
        onClick={onClose}
      >
        Cancel
      </OnboardingButton>
    </OnboardingStepModal>
  );
}

const problemText: Record<FolderProblem, string> = {
  name: "That name can’t be used for a folder.",
  exists: "A folder with that name is already there.",
  place: "Thencee can’t make a folder there.",
  other: "Couldn’t create the project.",
};

export function ProjectsStep({
  step,
  projects,
  selected,
  folder,
  busy,
  now,
  onFind,
  onAddFolder,
  onRetryFolder,
  onOpenSettings,
  onToggle,
  onGiveAccess,
  defaultPlace,
  choosePlace,
  onCreate,
  onContinue,
  onBack,
}: {
  step: OnboardingStep;
  projects: DiscoveredProject[];
  selected: string[];
  folder: string;
  busy: boolean;
  now?: Date;
  onFind: () => void;
  onAddFolder: () => void;
  onRetryFolder: () => void;
  onOpenSettings: () => void;
  onToggle: (path: string) => void;
  onGiveAccess: (path: string) => Promise<boolean>;
  defaultPlace: () => Promise<string>;
  choosePlace: (from: string) => Promise<string | null>;
  onCreate: (name: string, place: string) => Promise<CreateOutcome>;
  onContinue: () => Promise<boolean>;
  onBack: () => void;
}) {
  const toast = useOnboardingToast();
  const shown = useOnboardingStep("projects");
  const [creating, setCreating] = useState(false);
  const [name, setName] = useState("my-project");
  const [place, setPlace] = useState("");
  const [working, setWorking] = useState(false);
  const [clock] = useState(() => now ?? new Date());
  const chosen = new Set(selected);
  const ready = projects.filter(
    (project) => project.readable !== false && chosen.has(project.path),
  ).length;
  const listed = step === "select" || step === "partial-access";
  const openCreate = async () => {
    onboardingEvents.control("projects", "create_project");
    toast.clear();
    if (!place) setPlace(await defaultPlace().catch(() => ""));
    setCreating(true);
  };
  const create = async () => {
    onboardingEvents.control("projects", "create_confirm");
    setWorking(true);
    const outcome = await onCreate(name.trim(), place);
    setWorking(false);
    setCreating(false);
    if (outcome === "closed") return;
    if (outcome === "created") {
      setName("my-project");
      return;
    }
    toast.show({
      kind: "project_create",
      message: problemText[outcome],
      sticky: true,
      action: {
        label: "Try again",
        onClick: () => {
          onboardingEvents.control("projects", "try_again");
          setCreating(true);
        },
      },
    });
  };
  const addFolder = () => {
    onboardingEvents.control("projects", "add_folder");
    toast.clear();
    onAddFolder();
  };
  const proceed = async () => {
    onboardingEvents.control("projects", "continue");
    const picked = projects.filter(
      (project) => project.readable !== false && chosen.has(project.path),
    );
    const made = picked.filter((project) => project.created).length;
    onboardingEvents.choice("project_count", countBucket(picked.length));
    onboardingEvents.choice(
      "project_origin",
      made === 0 ? "scanned" : made === picked.length ? "created" : "mixed",
    );
    toast.clear();
    shown.completeOnLeave();
    if (!(await onContinue())) {
      shown.stay();
      toast.show({
        kind: "other",
        message: "Couldn’t check your projects.",
        sticky: true,
        action: { label: "Try again", onClick: () => void proceed() },
      });
    }
  };
  return (
    <OnboardingShell
      dot={2}
      title="Which projects do you want to add?"
      headline={"Nothing is shared\nuntil you choose it"}
      visual={<ProjectsVisual />}
      footer={
        <OnboardingFooter
          backDisabled={busy}
          onBack={() => {
            onboardingEvents.control("projects", "back");
            onBack();
          }}
        >
          <OnboardingButton
            variant="primary"
            disabled={busy || !listed || ready === 0}
            onClick={() => void proceed()}
          >
            <Label width={145}>Choose what to share</Label>
          </OnboardingButton>
        </OnboardingFooter>
      }
    >
      <section className="ob-projects" aria-labelledby="ob-projects-title">
        <header className="ob-projects__header">
          <div className="ob-projects__heading">
            <h2 id="ob-projects-title">Projects</h2>
            {listed && (
              <p className="ob-projects__count" aria-live="polite">
                {ready} of {projects.length} selected
              </p>
            )}
          </div>
          <button
            type="button"
            className="ob-pill"
            disabled={busy}
            onClick={addFolder}
          >
            <BookPlusIcon size={12} strokeWidth={1.75} aria-hidden="true" />
            <Label width={70}>Add a folder</Label>
          </button>
        </header>
        {step === "scanning" ? (
          <State
            loading
            icon={LoaderIcon}
            title="Finding your projects"
            line="Reading Claude Code and Codex history on this Mac."
          />
        ) : step === "empty" ? (
          <State
            icon={FolderXIcon}
            title="No projects found"
            line="Nothing in your Claude Code or Codex history yet. Start a new project, or add a folder you already have."
          >
            <OnboardingButton
              variant="primary"
              disabled={busy}
              onClick={() => void openCreate()}
            >
              <Label width={106}>Create a project</Label>
            </OnboardingButton>
            <OnboardingButton
              variant="secondary"
              disabled={busy}
              onClick={addFolder}
            >
              <Label width={82}>Add a folder</Label>
            </OnboardingButton>
          </State>
        ) : step === "access-error" ? (
          <State
            stacked
            icon={folder ? FolderLockIcon : ShieldAlertIcon}
            title={
              folder
                ? "This folder needs access"
                : "Can’t read your coding history"
            }
            line={
              folder
                ? "Allow Thencee to read it in System Settings."
                : "Allow access in Privacy & Security, or add a folder."
            }
          >
            <OnboardingButton
              variant="primary"
              disabled={busy}
              onClick={() => {
                onboardingEvents.control("projects", "open_system_settings");
                onOpenSettings();
              }}
            >
              <Label width={148}>Open System Settings</Label>
            </OnboardingButton>
            {folder ? (
              <OnboardingButton
                variant="secondary"
                disabled={busy}
                onClick={() => {
                  onboardingEvents.control("projects", "try_again");
                  onRetryFolder();
                }}
              >
                Try again
              </OnboardingButton>
            ) : (
              <OnboardingButton
                variant="secondary"
                disabled={busy}
                onClick={addFolder}
              >
                Add a folder
              </OnboardingButton>
            )}
          </State>
        ) : listed ? (
          <>
            <ul className="ob-projects__list">
              {projects.map((project) => {
                const blocked = project.readable === false;
                return (
                  <li className="ob-projects__row" key={project.path}>
                    <label
                      className="ob-projects__pick"
                      data-blocked={blocked || undefined}
                    >
                      <input
                        type="checkbox"
                        checked={!blocked && chosen.has(project.path)}
                        disabled={blocked}
                        onChange={() => {
                          onboardingEvents.control(
                            "projects",
                            "project_toggle",
                          );
                          onToggle(project.path);
                        }}
                      />
                      <span className="ob-check" aria-hidden="true">
                        <CheckIcon strokeWidth={2.5} />
                      </span>
                      <span className="ob-projects__about">
                        <span className="ob-projects__name">
                          {project.name}
                        </span>
                        <span
                          className="ob-projects__meta"
                          title={project.path}
                        >
                          {projectLine(project, clock)}
                        </span>
                      </span>
                    </label>
                    {blocked ? (
                      <button
                        type="button"
                        className="ob-pill ob-pill--row"
                        disabled={busy}
                        aria-label={`Give access to ${project.name}`}
                        onClick={() => {
                          onboardingEvents.control("projects", "give_access");
                          toast.clear();
                          void onGiveAccess(project.path).then((given) => {
                            if (!given)
                              toast.show({
                                kind: "folder_access",
                                message:
                                  "Thencee still can’t read that folder.",
                              });
                          });
                        }}
                      >
                        <Label width={69}>Give access</Label>
                      </button>
                    ) : (
                      project.sources.length > 0 && (
                        <span className="ob-projects__agents">
                          {(["claude", "codex"] as const)
                            .filter((source) =>
                              project.sources.includes(source),
                            )
                            .map((source) => (
                              <span key={source}>
                                <img
                                  src={onboardingArt(
                                    `agents/${source === "claude" ? "claude" : "openai"}-14.svg`,
                                  )}
                                  width={14}
                                  height={14}
                                  alt={
                                    source === "claude"
                                      ? "Claude Code"
                                      : "Codex"
                                  }
                                />
                              </span>
                            ))}
                        </span>
                      )
                    )}
                  </li>
                );
              })}
            </ul>
            {projects.length > 1 && <div className="ob-projects__fade" />}
          </>
        ) : (
          <State
            narrow
            icon={FolderSearchIcon}
            size={24}
            stroke={2}
            title="Find your projects"
            line="Thencee looks for projects you’ve used with Claude Code and Codex."
          >
            <OnboardingButton
              variant="primary"
              disabled={busy}
              onClick={() => {
                onboardingEvents.control("projects", "find_projects");
                toast.clear();
                onFind();
              }}
            >
              <TelescopeIcon size={16} strokeWidth={2} aria-hidden="true" />
              <Label width={87}>Find projects</Label>
            </OnboardingButton>
          </State>
        )}
      </section>
      {creating && (
        <CreateDialog
          name={name}
          place={place}
          busy={working}
          onName={setName}
          onPlace={() => {
            onboardingEvents.control("projects", "create_location");
            void choosePlace(place).then((picked) => {
              if (picked) setPlace(picked);
            });
          }}
          onCreate={() => void create()}
          onClose={() => {
            onboardingEvents.control("projects", "create_cancel");
            setCreating(false);
          }}
        />
      )}
    </OnboardingShell>
  );
}
