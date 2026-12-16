import { ArrowRightIcon, FolderIcon, PlusIcon } from "lucide-react";
import React, { useState } from "react";
import { Modal, type ModalSize } from "../ui/modal.js";
import { Button } from "../ui/button.js";
import { Icon, type ControlSize } from "../ui/icon.js";
import { IconButton } from "../ui/icon-button.js";
import { TextField } from "../ui/text-field.js";
import { SearchField } from "../ui/search-field.js";
import { Textarea } from "../ui/textarea.js";
import { Switch } from "../ui/switch.js";
import "./design-system-gallery.css";

const samples = ["Design decisions", "Project setup", "Release notes"];
export default function DesignSystem({ onClose }: { onClose: () => void }) {
  const [section, setSection] = useState("Inputs");
  const [size, setSize] = useState<ControlSize>("md");
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const [query, setQuery] = useState("");
  const [sample, setSample] = useState<ModalSize | null>(null);
  const results = samples.filter((item) =>
    item.toLowerCase().includes(query.toLowerCase()),
  );
  return (
    <Modal
      onClose={onClose}
      title="Design system"
      size="wide"
      closeLabel="Close design system"
      className="design-system-gallery"
      onEscapeKeyDown={(event) => {
        if (
          event.target instanceof HTMLInputElement &&
          event.target.type === "search" &&
          query
        ) {
          event.preventDefault();
          setQuery("");
        }
      }}
    >
      <p className="ds-summary">
        Actual app components · Inter Variable · Lucide
      </p>
      <nav className="ds-navigation" aria-label="Design system sections">
        {["Foundations", "Buttons", "Inputs", "Modals"].map((item) => (
          <Button
            key={item}
            variant="tertiary"
            aria-pressed={section === item}
            onClick={() => setSection(item)}
          >
            {item}
          </Button>
        ))}
      </nav>
      <div className="ds-content">
        {section === "Foundations" && (
          <section>
            <h2>Corner radii</h2>
            <p>
              Buttons use 10/9/8px corners at LG/MD/SM. Fields retain the shared
              control radius.
            </p>
            <div className="ds-radii">
              {[
                ["none", "0px"],
                ["detail", "4px"],
                ["control", "9px"],
                ["surface", "12px"],
                ["overlay", "16px"],
                ["full", "9999px"],
              ].map(([token, value]) => (
                <div key={token}>
                  <div style={{ borderRadius: `var(--radius-${token})` }} />
                  <strong>{value}</strong>
                  <p>radius-{token}</p>
                </div>
              ))}
            </div>
            <h2>Surface and text</h2>
            <div className="ds-radii">
              {["primary", "secondary", "tertiary"].map((token) => (
                <div key={token}>
                  <div style={{ background: `var(--surface-${token})` }} />
                  <p>surface-{token}</p>
                </div>
              ))}
            </div>
            <p className="ds-type-primary">Primary text</p>
            <p className="ds-type-secondary">Secondary text</p>
            <p className="ds-type-tertiary">Tertiary text</p>
            <h2>Inter Variable</h2>
            <p className="ds-font-example">Create space for your next idea.</p>
            <p>Local font assets and the same typography tokens as Thencee.</p>
          </section>
        )}
        {section === "Modals" && (
          <section>
            <h2>Modal</h2>
            <p>
              The Share dialog frame: title row with a close button, a body that
              scrolls, and actions at the end of the footer.
            </p>
            <div className="ds-button-row">
              {(
                [
                  ["compact", 340],
                  ["default", 390],
                  ["wide", 640],
                ] as const
              ).map(([modalSize, width]) => (
                <Button key={modalSize} onClick={() => setSample(modalSize)}>
                  {modalSize} / {width}px
                </Button>
              ))}
            </div>
            {sample && (
              <Modal
                title="Delete shared plan"
                size={sample}
                onClose={() => setSample(null)}
                footer={
                  <>
                    <Button
                      size="sm"
                      variant="tertiary"
                      onClick={() => setSample(null)}
                    >
                      Cancel
                    </Button>
                    <Button
                      size="sm"
                      variant="primary"
                      onClick={() => setSample(null)}
                    >
                      Confirm
                    </Button>
                  </>
                }
              >
                <p>
                  Everyone in the project loses this plan. Local copies follow
                  sync and review rules.
                </p>
              </Modal>
            )}
          </section>
        )}
        {section === "Buttons" && (
          <section>
            <h2>Buttons and icons</h2>
            <p>
              Hover, press, or use Tab to inspect the real interaction states.
            </p>
            {(["lg", "md", "sm"] as const).map((buttonSize) => (
              <div className="ds-button-row" key={buttonSize}>
                <span>
                  {buttonSize} /{" "}
                  {buttonSize === "lg" ? 40 : buttonSize === "md" ? 36 : 32}px
                </span>
                {(["primary", "secondary", "tertiary"] as const).map(
                  (variant) => (
                    <React.Fragment key={variant}>
                      <Button variant={variant} size={buttonSize}>
                        {variant === "tertiary" ? null : (
                          <Icon icon={FolderIcon} />
                        )}
                        {variant}
                      </Button>
                      <IconButton
                        variant={variant}
                        size={buttonSize}
                        icon={PlusIcon}
                        aria-label={`${variant} ${buttonSize} add`}
                      />
                    </React.Fragment>
                  ),
                )}
              </div>
            ))}
          </section>
        )}
        {section === "Inputs" && (
          <>
            <div className="ds-section-heading">
              <div>
                <h2>Input fields</h2>
                <p>
                  Flat surfaces. Shared corners. Space between icon and text.
                </p>
              </div>
              <div
                className="ds-size-picker"
                role="group"
                aria-label="Input size"
              >
                {(["lg", "md", "sm"] as const).map((item) => (
                  <Button
                    key={item}
                    size="sm"
                    variant="tertiary"
                    aria-pressed={size === item}
                    onClick={() => setSize(item)}
                  >
                    {item}
                  </Button>
                ))}
              </div>
            </div>
            <div className="ds-live-grid">
              <form
                className="ds-demo"
                onSubmit={(event) => {
                  event.preventDefault();
                  setError(
                    name.trim() ? "" : "Enter a project name to continue.",
                  );
                  setMessage(
                    name.trim()
                      ? "Looks good. This example does not create a project."
                      : "",
                  );
                }}
                noValidate
              >
                <TextField
                  size={size}
                  label="Project name"
                  icon={FolderIcon}
                  placeholder="e.g. Website redesign"
                  value={name}
                  required
                  hint="Choose a name that is easy to recognize."
                  error={error}
                  onChange={(event) => {
                    setName(event.target.value);
                    setError("");
                    setMessage("");
                  }}
                />
                <div className="ds-form-action">
                  <Button type="submit" variant="primary" size={size}>
                    Continue
                    <Icon icon={ArrowRightIcon} />
                  </Button>
                </div>
                <p className="ds-message" role="status">
                  {message}
                </p>
              </form>
              <div className="ds-demo">
                <SearchField
                  label="Search sample resources"
                  placeholder="Search memories"
                  size={size}
                  value={query}
                  onValueChange={setQuery}
                />
                <p className="ds-search-count" role="status">
                  {results.length
                    ? `${results.length} sample resource${results.length === 1 ? "" : "s"}`
                    : "No matching sample resources"}
                </p>
                <ul className="ds-results">
                  {results.map((item) => (
                    <li key={item}>{item}</li>
                  ))}
                </ul>
              </div>
            </div>
            <section className="ds-state-section">
              <h2>States</h2>
              <p>
                Hover and focus appearances are pinned for comparison. All other
                fields use their native behavior.
              </p>
              <div className="ds-states">
                <TextField
                  label="Default"
                  size={size}
                  icon={FolderIcon}
                  placeholder="Project name"
                />
                <TextField
                  label="Hover"
                  className="ds-hover"
                  size={size}
                  icon={FolderIcon}
                  placeholder="Project name"
                />
                <TextField
                  label="Focus"
                  className="ds-focus"
                  size={size}
                  icon={FolderIcon}
                  placeholder="Project name"
                />
                <TextField
                  label="Filled"
                  size={size}
                  icon={FolderIcon}
                  defaultValue="Website redesign"
                />
                <TextField
                  label="Error"
                  size={size}
                  icon={FolderIcon}
                  placeholder="Project name"
                  error="Enter a project name to continue."
                />
                <TextField
                  label="Disabled"
                  size={size}
                  icon={FolderIcon}
                  placeholder="Project name"
                  disabled
                />
                <TextField
                  label="Read-only"
                  size={size}
                  icon={FolderIcon}
                  defaultValue="Website redesign"
                  readOnly
                  hint="You can select and copy this value."
                />
              </div>
            </section>
            <section className="ds-state-section">
              <h2>Switches</h2>
              <div className="ds-states">
                <label className="ds-switch-row">
                  <span>Off</span>
                  <Switch />
                </label>
                <label className="ds-switch-row">
                  <span>On</span>
                  <Switch defaultChecked />
                </label>
                <label className="ds-switch-row">
                  <span>Disabled off</span>
                  <Switch disabled />
                </label>
                <label className="ds-switch-row">
                  <span>Disabled on</span>
                  <Switch defaultChecked disabled />
                </label>
              </div>
            </section>
            <section className="ds-state-section">
              <h2>Textarea</h2>
              <div className="ds-live-grid">
                <Textarea
                  label="Description"
                  placeholder="Add context for your collaborators…"
                  hint="Optional. Enter adds a new line; drag the corner to resize."
                  size={size}
                />
                <Textarea
                  label="Read-only description"
                  defaultValue="A shared workspace for project memories, skills, and sessions."
                  size={size}
                  readOnly
                />
              </div>
            </section>
            <p className="ds-footnote">
              {size === "lg"
                ? "40px height · 14px text · 20px icon container · 16px glyph · 12px gap"
                : size === "md"
                  ? "36px height · 14px text · 20px icon container · 16px glyph · 12px gap"
                  : "32px height · 12px text · 18px icon container · 14px glyph · 8px gap"}{" "}
              · 9px corners
            </p>
          </>
        )}
      </div>
    </Modal>
  );
}
