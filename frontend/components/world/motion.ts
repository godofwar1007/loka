import type { Transition } from "motion/react";

export const EASE_SMOOTH = [0.22, 1, 0.36, 1] as const;
export const EASE_SNAP = [0.23, 1, 0.32, 1] as const;
export const EASE_COLLAPSIBLE = [0.215, 0.61, 0.355, 1] as const;

export const COLLAPSIBLE_OPEN: Transition = { duration: 0.32, ease: EASE_COLLAPSIBLE };
export const COLLAPSIBLE_CLOSE: Transition = { duration: 0.24, ease: EASE_COLLAPSIBLE };

const OPEN: Transition = { type: "spring", bounce: 0, visualDuration: 0.24 };
const CLOSE: Transition = { duration: 0.15, ease: EASE_SMOOTH };

const DIALOG_OPEN: Transition = { type: "spring", bounce: 0, visualDuration: 0.24 };

const DIALOG_MOTION = {
  initial: { opacity: 0, transform: "translateY(10px) scale(0.97)" },
  animate: {
    opacity: 1,
    transform: "translateY(0px) scale(1)",
    transition: { ...DIALOG_OPEN, opacity: { duration: 0.12, ease: "linear" } },
  },
  exit: {
    opacity: 0,
    transform: "translateY(6px) scale(0.985)",
    transition: { duration: 0.14, ease: EASE_SMOOTH },
  },
};
const SHEET_EASE = [0.32, 0.72, 0, 1] as const;
export const SHEET_MOTION = {
  initial: { opacity: 1, transform: "translateY(100%) scale(1)" },
  animate: { opacity: 1, transform: "translateY(0%) scale(1)", transition: { duration: 0.36, ease: SHEET_EASE } },
  exit: { opacity: 1, transform: "translateY(100%) scale(1)", transition: { duration: 0.24, ease: EASE_SMOOTH } },
};

export function isPhone(): boolean {
  return typeof window !== "undefined" && window.matchMedia("(max-width: 767px)").matches;
}

export const MODAL_MOTION = Object.defineProperties({} as typeof DIALOG_MOTION, {
  initial: { enumerable: true, get: () => (isPhone() ? SHEET_MOTION : DIALOG_MOTION).initial },
  animate: { enumerable: true, get: () => (isPhone() ? SHEET_MOTION : DIALOG_MOTION).animate },
  exit: { enumerable: true, get: () => (isPhone() ? SHEET_MOTION : DIALOG_MOTION).exit },
});

export const VIEW_MOTION = {
  initial: { opacity: 0 },
  animate: { opacity: 1, transition: { duration: 0.16, ease: EASE_SMOOTH } },
  exit: { opacity: 0, transition: CLOSE },
};

export const REVEAL_MOTION = {
  initial: { opacity: 0 },
  animate: { opacity: 1, transition: { duration: 0.18, ease: EASE_SMOOTH } },
  exit: { opacity: 0, transition: { duration: 0.1, ease: EASE_SNAP } },
};

export function scrimMotion(blur = 6) {
  const off = { opacity: 0, backdropFilter: "blur(0px)" };
  const on = { opacity: 1, backdropFilter: `blur(${blur}px)` };
  return {
    initial: off,
    animate: { ...on, transition: DIALOG_OPEN },
    exit: { ...off, transition: CLOSE },
  };
}

export const SCRIM_MOTION = scrimMotion(6);

export const SPRING_SNAPPY: Transition = { type: "spring", stiffness: 420, damping: 34, mass: 0.9 };

export const NOTICE_MOTION = {
  initial: { opacity: 0, y: -16, scale: 0.94 },
  animate: { opacity: 1, y: 0, scale: 1, transition: { ...SPRING_SNAPPY, opacity: { duration: 0.18 } } },
  exit: { opacity: 0, y: -8, scale: 0.96, transition: { duration: 0.18, ease: EASE_SMOOTH } },
  transition: { layout: SPRING_SNAPPY },
};

export const BOTTOM_TOAST_MOTION = {
  initial: { opacity: 0, y: 14, scale: 0.95 },
  animate: { opacity: 1, y: 0, scale: 1, transition: { ...SPRING_SNAPPY, opacity: { duration: 0.18 } } },
  exit: { opacity: 0, y: 10, scale: 0.96, transition: { duration: 0.16, ease: EASE_SMOOTH } },
  transition: { layout: SPRING_SNAPPY },
};

const CHIP_OPEN: Transition = { type: "spring", bounce: 0, visualDuration: 0.24, opacity: { duration: 0.12, ease: "linear" } };

export function chipMotion(from: "top" | "bottom") {
  const dir = from === "top" ? -1 : 1;
  return {
    initial: { opacity: 0, transform: `translateY(${dir * 10}px) scale(0.94)` },
    animate: { opacity: 1, transform: "translateY(0px) scale(1)", transition: CHIP_OPEN },
    exit: { opacity: 0, transform: `translateY(${dir * 8}px) scale(0.96)`, transition: { duration: 0.18, ease: EASE_SMOOTH } },
  };
}

const DRAWER: Transition = { type: "spring", bounce: 0, visualDuration: 0.36 };

export const SIDE_CONTENT_MOTION = {
  initial: { opacity: 0, transform: "translateX(48px)" },
  animate: { opacity: 1, transform: "translateX(0px)", transition: { ...DRAWER, opacity: { duration: 0.18 } } },
  exit: { opacity: 0, transform: "translateX(64px)", transition: { duration: 0.26, ease: EASE_SMOOTH, opacity: { duration: 0.2, ease: EASE_SMOOTH } } },
};

export const DROP_HINT_MOTION = {
  initial: { opacity: 0, scale: 0.96 },
  animate: { opacity: 1, scale: 1, transition: { type: "spring" as const, bounce: 0, visualDuration: 0.18, opacity: { duration: 0.12 } } },
  exit: { opacity: 0, scale: 0.96, transition: { duration: 0.12, ease: EASE_SMOOTH } },
};

export const SWAP_MOTION = {
  initial: { opacity: 0 },
  animate: { opacity: 1, transition: { duration: 0.2, ease: EASE_SMOOTH } },
  exit: { opacity: 0, transition: { duration: 0.12, ease: EASE_SMOOTH } },
};

const POP_IN: Transition = { type: "spring", bounce: 0, visualDuration: 0.16, opacity: { duration: 0.08, ease: "linear" } };
const POP_OUT: Transition = { duration: 0.1, ease: EASE_SMOOTH };

export const POPOVER_MOTION = {
  initial: { opacity: 0, transform: "scale(0.95)" },
  animate: { opacity: 1, transform: "scale(1)", transition: POP_IN },
  exit: { opacity: 0, transform: "scale(0.97)", transition: POP_OUT },
};

export const SLOT_ICON_MOTION = {
  initial: { opacity: 0, transform: "scale(0.5)" },
  animate: { opacity: 1, transform: "scale(1)", transition: POP_IN },
  exit: { opacity: 0, transform: "scale(0.5)", transition: POP_OUT },
};

export const SUBMENU_MOTION = {
  initial: { opacity: 0, transform: "translateX(-4px) scale(0.97)" },
  animate: { opacity: 1, transform: "translateX(0px) scale(1)", transition: POP_IN },
  exit: { opacity: 0, transform: "translateX(-2px) scale(1)", transition: POP_OUT },
};

export const POPOVER_LAYOUT_MOTION = {
  initial: { opacity: 0, scale: 0.95 },
  animate: { opacity: 1, scale: 1, transition: POP_IN },
  exit: { opacity: 0, scale: 0.97, transition: POP_OUT },
};

export const SEGMENT_SPRING: Transition = { type: "spring", bounce: 0, visualDuration: 0.24 };

export const CARD_LAYOUT: Transition = { layout: { type: "spring", bounce: 0, visualDuration: 0.3 } };

export const STEP_SHIFT = 24;
export const STEP_ENTER: Transition = { duration: 0.3, ease: [0.25, 0.1, 0.35, 1] };
export const STEP_EXIT: Transition = { duration: 0.15, ease: [0, 0, 0.58, 1] };
export const STEP_HEIGHT: Transition = { duration: 0.45, ease: [0.4, 0, 0.1, 1] };
export const STEP_FADE: Transition = { duration: 0.2, ease: EASE_SNAP };
export const PRESS_SPRING: Transition = { type: "spring", stiffness: 550, damping: 30 };
