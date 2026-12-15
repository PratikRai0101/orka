import { PaperclipIcon, XIcon } from "@primer/octicons-react";
import { useRef, useState } from "react";
import { createRequestId } from "../../lib/request-id.js";
import { Button } from "../ui/button.js";
import { Icon } from "../ui/icon.js";
import { IconButton } from "../ui/icon-button.js";
import type { InboxImageUpload } from "./use-inbox.js";

const imageTypes = [
  "image/png",
  "image/jpeg",
  "image/gif",
  "image/webp",
] as const;
const maxImageBytes = 768 * 1024;
const maxTotalBytes = 1024 * 1024;
export const inboxImagesTooLarge =
  "Use at most 768 KB per image and 1 MB combined.";
export const inboxInvalidSubmission =
  "Check your text and use readable PNG, JPEG, GIF or WebP images.";

type SelectedImage = {
  id: string;
  file: File;
  contentType: InboxImageUpload["contentType"];
};

export function useInboxImageSelection() {
  const [files, setFiles] = useState<SelectedImage[]>([]);
  const [error, setError] = useState<string>();
  const select = (selected: File[]) => {
    if (files.length + selected.length > 4) {
      setError("Attach up to 4 images.");
      return;
    }
    const next = [...files];
    let bytes = files.reduce((sum, { file }) => sum + file.size, 0);
    for (const file of selected) {
      const contentType = imageTypes.find((type) => type === file.type);
      if (!contentType || file.size === 0) {
        setError("Choose a PNG, JPEG, GIF or WebP image.");
        return;
      }
      const name = file.name.trim();
      if (!name || Array.from(name).length > 160 || /\p{Cc}/u.test(name)) {
        setError(
          "Use image names of 1–160 characters without control characters.",
        );
        return;
      }
      bytes += file.size;
      if (file.size > maxImageBytes || bytes > maxTotalBytes) {
        setError(inboxImagesTooLarge);
        return;
      }
      next.push({ id: createRequestId(), file, contentType });
    }
    setError(undefined);
    setFiles(next);
  };
  const remove = (id: string) => {
    setFiles(files.filter((file) => file.id !== id));
    setError(undefined);
  };
  const clear = () => {
    setFiles([]);
    setError(undefined);
  };
  return { files, error, select, remove, clear, setError };
}

export function readInboxImages(files: SelectedImage[]) {
  return Promise.all(
    files.map(
      ({ file, contentType }) =>
        new Promise<InboxImageUpload>((resolve, reject) => {
          const reader = new FileReader();
          reader.addEventListener("error", reject, { once: true });
          reader.addEventListener("abort", reject, { once: true });
          reader.addEventListener(
            "load",
            () => {
              if (typeof reader.result !== "string") {
                reject(new Error("Image data unavailable"));
                return;
              }
              resolve({
                name: file.name.trim(),
                contentType,
                data: reader.result.slice(reader.result.indexOf(",") + 1),
              });
            },
            { once: true },
          );
          reader.readAsDataURL(file);
        }),
    ),
  );
}

export function InboxImagePicker({
  selection,
  disabled,
  onEdit,
}: {
  selection: ReturnType<typeof useInboxImageSelection>;
  disabled: boolean;
  onEdit: () => void;
}) {
  const input = useRef<HTMLInputElement>(null);
  const add = useRef<HTMLButtonElement>(null);
  return (
    <div className="inbox-image-picker">
      <input
        ref={input}
        type="file"
        hidden
        aria-label="Images"
        tabIndex={-1}
        accept={imageTypes.join(",")}
        multiple
        disabled={disabled}
        onChange={(event) => {
          const files = Array.from(event.target.files ?? []);
          event.target.value = "";
          if (files.length) {
            onEdit();
            selection.select(files);
          }
        }}
      />
      <Button
        ref={add}
        type="button"
        size="sm"
        disabled={disabled}
        onClick={() => input.current?.click()}
      >
        <Icon icon={PaperclipIcon} /> Attach images
      </Button>
      {selection.files.length > 0 && (
        <ul aria-label="Selected images">
          {selection.files.map(({ id, file }) => (
            <li key={id}>
              <bdi title={file.name}>{file.name}</bdi>
              <IconButton
                icon={XIcon}
                type="button"
                size="sm"
                variant="tertiary"
                disabled={disabled}
                aria-label={`Remove ${file.name}`}
                onClick={() => {
                  onEdit();
                  selection.remove(id);
                  add.current?.focus();
                }}
              />
            </li>
          ))}
        </ul>
      )}
      {selection.error && (
        <p role="alert" className="inbox-image-picker-error">
          {selection.error}
        </p>
      )}
    </div>
  );
}
