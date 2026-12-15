import { useEffect, useMemo, useRef, useState } from "react";

export const PREVIEW_OPEN_DELAY = 250;
export const PREVIEW_CLOSE_DELAY = 100;

export function useHoverPreview<T>() {
  const [target, setTarget] = useState<T>();
  const timer = useRef(0);
  const shown = useRef(false);
  const preview = useMemo(() => {
    const after = (delay: number, next?: T) => {
      window.clearTimeout(timer.current);
      const apply = () => {
        timer.current = 0;
        shown.current = next !== undefined;
        setTarget(next);
      };
      if (delay) timer.current = window.setTimeout(apply, delay);
      else apply();
    };
    return {
      show: (next: T, hover = false) =>
        after(hover && !shown.current ? PREVIEW_OPEN_DELAY : 0, next),
      leave: () => after(PREVIEW_CLOSE_DELAY),
      hide: () => {
        if (timer.current || shown.current) after(0);
      },
    };
  }, []);
  useEffect(() => {
    const dismiss = (event: KeyboardEvent) => {
      if (event.key === "Escape") preview.hide();
    };
    window.addEventListener("keydown", dismiss);
    window.addEventListener("scroll", preview.hide, true);
    return () => {
      window.removeEventListener("keydown", dismiss);
      window.removeEventListener("scroll", preview.hide, true);
    };
  }, [preview]);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  return [target, preview] as const;
}
