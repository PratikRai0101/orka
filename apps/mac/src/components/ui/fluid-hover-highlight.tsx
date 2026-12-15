// Fluid Functionalism registry source, adapted only for Orka imports and CSS tokens.
// https://www.fluidfunctionalism.com/docs/fluid-hover
"use client";

import { motion, AnimatePresence, type Transition } from "motion/react";
import { spring } from "../../lib/springs.js";
import { useUiMotion } from "./use-ui-motion.js";
import type {
  ItemRect,
  UseFluidHoverReturn,
} from "../../hooks/use-fluid-hover.js";

export type FluidHoverSource = Pick<
  UseFluidHoverReturn,
  "activeIndex" | "itemRects" | "isMeasured" | "session"
>;

interface HighlightFromHook {
  hover: FluidHoverSource;
  hidden?: boolean;
  rect?: never;
  session?: never;
}

interface HighlightFromRect {
  rect: ItemRect | null;
  session: number;
  hover?: never;
  hidden?: never;
}

export type FluidHoverHighlightProps = (
  HighlightFromHook | HighlightFromRect
) & {
  from?: ItemRect | null;
  className?: string;
  transition?: Transition | false;
};

const snap: Transition = { duration: 0 };

export function toTarget(rect: ItemRect) {
  return { x: rect.left, y: rect.top, width: rect.width, height: rect.height };
}

export function resolveHighlightTransition(
  transition: Transition | false | undefined,
  reduceMotion: boolean,
): Transition {
  const positional =
    transition === false || reduceMotion ? snap : (transition ?? spring.fast);
  return { ...positional, opacity: snap };
}

export function resolveHighlightSource(props: FluidHoverHighlightProps): {
  rect: ItemRect | null;
  session: number;
} {
  if (props.hover) {
    const { activeIndex, itemRects, isMeasured, session } = props.hover;
    const rect =
      !props.hidden && isMeasured && activeIndex !== null
        ? (itemRects[activeIndex] ?? null)
        : null;
    return { rect, session };
  }
  return { rect: props.rect, session: props.session };
}

export function FluidHoverHighlight(props: FluidHoverHighlightProps) {
  const { from, className, transition } = props;
  const { rect, session } = resolveHighlightSource(props);
  const { reduced, transition: fadeOut } = useUiMotion("--motion-duration-150");
  return (
    <AnimatePresence>
      {rect && (
        <motion.div
          key={session}
          data-slot="fluid-hover-highlight"
          className={["fluid-hover-highlight", className]
            .filter(Boolean)
            .join(" ")}
          initial={{ opacity: 1, ...toTarget(from ?? rect) }}
          animate={{ opacity: 1, ...toTarget(rect) }}
          exit={{ opacity: 0, transition: fadeOut }}
          transition={resolveHighlightTransition(transition, reduced)}
        />
      )}
    </AnimatePresence>
  );
}
