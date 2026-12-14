import { useMemo } from "react";
import { useReducedMotion, type Transition } from "motion/react";

export function useUiMotion(durationToken: string) {
  const reduced = useReducedMotion();
  const transition = useMemo<Transition>(() => {
    const styles = getComputedStyle(document.documentElement);
    const duration = styles.getPropertyValue(durationToken).trim();
    const points = styles
      .getPropertyValue("--motion-ease")
      .match(/[\d.]+/g)
      ?.map(Number);
    return {
      duration:
        (Number.parseFloat(duration) || 0) /
        (duration.endsWith("ms") ? 1000 : 1),
      ease:
        points?.length === 4
          ? (points as [number, number, number, number])
          : "easeOut",
    };
  }, [durationToken]);
  return {
    reduced: Boolean(reduced),
    transition: reduced ? { duration: 0 } : transition,
  };
}
