import { productAction } from "../platform/desktop-usage.js";
import { useCallback, useEffect, useRef, useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { invoke } from "../platform/product-command.js";
import { listen } from "@tauri-apps/api/event";

export interface DesktopRelease {
  version: string;
  sha256: string;
  notes: string;
}

interface UpdateStatus {
  installedVersion: string;
  update?: DesktopRelease;
  updateAudience?: "early" | "public";
  stagedVersion?: string;
  release?: DesktopRelease;
  message?: string;
  supported?: boolean;
}

interface UpdateProgress {
  phase: "downloading" | "verifying" | "restarting";
  downloadedBytes?: number;
  totalBytes?: number;
}

export function useDesktopUpdates(scope: string, owner: string | null) {
  const [result, setResult] = useState<{
    scope: string;
    status: UpdateStatus;
    checkedAt?: Date;
  }>();
  const status = result?.scope === scope ? result.status : undefined;
  const checkedAt = result?.scope === scope ? result.checkedAt : undefined;
  const [checking, setChecking] = useState(isTauri);
  const [error, setError] = useState("");
  const [preparing, setPreparing] = useState(false);
  const [stagedKey, setStagedKey] = useState<string>();
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<UpdateProgress>();
  const [actionError, setActionError] = useState("");
  const checkingRef = useRef<{ scope: string } | null>(null);
  const prepareRequestRef = useRef<{ key: string } | null>(null);
  const attemptedPrepareRef = useRef<string | null>(null);
  const installingRef = useRef(false);
  const active = useRef(true);

  const updateVersion = status?.update?.version;
  const updateSha256 = status?.update?.sha256;
  const updateKey =
    updateVersion && updateSha256
      ? `${scope}:${updateVersion}:${updateSha256}`
      : undefined;
  const ready = Boolean(
    updateVersion &&
    (status.stagedVersion === updateVersion || stagedKey === updateKey),
  );

  const check = useCallback(
    async (manual = false) => {
      if (
        !isTauri() ||
        checkingRef.current?.scope === scope ||
        installingRef.current ||
        prepareRequestRef.current
      )
        return;
      if (manual) {
        attemptedPrepareRef.current = null;
        productAction()("desktop_update_check_requested");
      }
      const request = { scope };
      checkingRef.current = request;
      setChecking(true);
      setError("");
      try {
        const next = await invoke<UpdateStatus>("update_status", {
          manual,
          owner,
        });
        if (!active.current || checkingRef.current !== request) return;
        if (next.message && next.supported !== false) {
          setError(next.message);
          setResult((previous) =>
            previous?.scope === scope &&
            previous.status.updateAudience !== "early"
              ? previous
              : { scope, status: next },
          );
        } else {
          if (next.stagedVersion !== next.update?.version) {
            setStagedKey(undefined);
          }
          setResult({
            scope,
            status: next,
            checkedAt: next.supported === false ? undefined : new Date(),
          });
        }
      } catch (reason) {
        if (!active.current || checkingRef.current !== request) return;
        setResult((previous) =>
          previous?.status.updateAudience === "early" ? undefined : previous,
        );
        setError(
          typeof reason === "string"
            ? reason
            : "Couldn’t check for updates. Check your connection and try again.",
        );
      } finally {
        if (checkingRef.current === request) {
          checkingRef.current = null;
          if (active.current) setChecking(false);
        }
      }
    },
    [owner, scope],
  );

  useEffect(() => {
    if (isTauri()) void invoke("update_ready").catch(() => {});
  }, []);

  useEffect(() => {
    active.current = true;
    if (!isTauri()) {
      setResult({
        scope,
        status: {
          installedVersion: "",
          supported: false,
          message: "Install the Orka desktop app to check for updates.",
        },
      });
      return;
    }
    setActionError("");
    setPreparing(false);
    prepareRequestRef.current = null;
    attemptedPrepareRef.current = null;
    void check();
    const timer = window.setInterval(() => void check(), 4 * 60 * 60 * 1000);
    return () => {
      active.current = false;
      checkingRef.current = null;
      prepareRequestRef.current = null;
      window.clearInterval(timer);
    };
  }, [check, scope]);

  useEffect(() => {
    if (
      !isTauri() ||
      !updateVersion ||
      !updateSha256 ||
      !updateKey ||
      ready ||
      installingRef.current ||
      prepareRequestRef.current ||
      attemptedPrepareRef.current === updateKey
    ) {
      return;
    }
    const request = { key: updateKey };
    attemptedPrepareRef.current = updateKey;
    prepareRequestRef.current = request;
    setPreparing(true);
    setProgress(undefined);
    setActionError("");
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void (async () => {
      try {
        unlisten = await listen<UpdateProgress>(
          "desktop-update-prepare-progress",
          ({ payload }) => {
            if (
              active.current &&
              !cancelled &&
              prepareRequestRef.current === request
            ) {
              setProgress(payload);
            }
          },
        );
        if (cancelled) return;
        const prepared = await invoke("update_prepare", {
          version: updateVersion,
          sha256: updateSha256,
          owner,
        }).then(
          () => true,
          () => false,
        );
        if (
          prepared &&
          active.current &&
          !cancelled &&
          prepareRequestRef.current === request
        ) {
          setStagedKey(updateKey);
        }
      } finally {
        unlisten?.();
        if (prepareRequestRef.current === request) {
          prepareRequestRef.current = null;
          if (active.current) {
            setPreparing(false);
            if (!installingRef.current) setProgress(undefined);
          }
        }
      }
    })();
    return () => {
      cancelled = true;
      unlisten?.();
      if (prepareRequestRef.current === request) {
        prepareRequestRef.current = null;
        if (active.current) {
          setPreparing(false);
          if (!installingRef.current) setProgress(undefined);
        }
      }
    };
  }, [owner, ready, updateKey, updateSha256, updateVersion]);

  const install = async () => {
    const update = status?.update;
    if (
      !update ||
      installingRef.current ||
      checkingRef.current ||
      prepareRequestRef.current
    )
      return;
    const record = productAction();
    record("desktop_update_install_started");
    installingRef.current = true;
    setInstalling(true);
    setProgress(undefined);
    setActionError("");
    let unlisten: (() => void) | undefined;
    try {
      unlisten = await listen<UpdateProgress>(
        "desktop-update-progress",
        ({ payload }) => {
          if (active.current) setProgress(payload);
        },
      );
      await invoke("update_install", {
        version: update.version,
        sha256: update.sha256,
        owner,
      });
    } catch (reason) {
      record("desktop_update_failed");
      if (active.current)
        setActionError(
          typeof reason === "string"
            ? reason
            : "Couldn’t install the update. Try again.",
        );
    } finally {
      unlisten?.();
      installingRef.current = false;
      if (active.current) setInstalling(false);
    }
  };

  const openChangelog = async (version: string) => {
    setActionError("");
    try {
      await invoke("open_update_changelog", { version });
    } catch {
      if (active.current)
        setActionError("Couldn’t open the changelog in your browser.");
    }
  };

  return {
    status,
    checking,
    checkedAt,
    error,
    check,
    preparing,
    ready,
    installing,
    progress,
    actionError,
    install,
    openChangelog,
  };
}

export type DesktopUpdates = ReturnType<typeof useDesktopUpdates>;
