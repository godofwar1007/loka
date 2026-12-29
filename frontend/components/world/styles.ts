export const FOCUS =
  "outline-hidden focus-visible:ring-1 focus-visible:ring-w-teal focus-visible:ring-offset-1 focus-visible:ring-offset-w-paper";
export const EASE = "duration-150 ease-w-press";
export const MENU =
  "z-60 overflow-hidden rounded-lg border border-w-line2 bg-w-paper p-1 text-w-text shadow-[0_1px_2px_rgb(var(--w-ink)/0.1),0_12px_32px_-10px_rgb(var(--w-ink)/0.4)] outline-hidden origin-(--radix-select-content-transform-origin,var(--radix-popover-content-transform-origin,top)) data-[state=open]:animate-w-menu-in data-[state=closed]:animate-w-menu-out motion-reduce:animate-none!";
export const PANE_TAB_STRIP = "@container/strip flex h-10 touch:h-12 shrink-0 items-center gap-1 overflow-hidden border-b-2 border-w-line bg-w-sand/60 px-2";

export const LIFT = "border-2 border-w-ink shadow-[0_3px_0_rgb(var(--w-ink))] ring-1 ring-inset ring-w-line2/45";

export const PANEL =
  `rounded-xl bg-w-paper text-w-text ${LIFT}`;
export const APP_FLAT = "group-data-app/app:rounded-none group-data-app/app:border-0 group-data-app/app:shadow-none group-data-app/app:ring-0";
export const WINDOW = `${PANEL} ${APP_FLAT} app-window`;
export const APP_HIDE = "[[data-app-rail]_.app-window>header_&]:hidden";
export const CHUNKY = `rounded-md border-2 border-w-ink shadow-[inset_0_1px_0_var(--w-lift-highlight),0_2px_0_rgb(var(--w-ink))] ring-1 ring-inset ring-w-line2/60 transition-[transform,translate,box-shadow,background-color,border-color,opacity] ${EASE} active:translate-y-0.5 active:shadow-[inset_0_1px_0_var(--w-lift-pressed-highlight)] disabled:pointer-events-none disabled:opacity-50 motion-reduce:translate-none motion-reduce:transition-colors ${FOCUS}`;

export const BTN = `inline-flex select-none items-center justify-center gap-1.5 whitespace-nowrap font-semibold ${CHUNKY}`;
export const BTN_MD = "h-8 px-3 text-w-sm touch:h-10";
export const BTN_SM = "h-7 px-2.5 text-w-xs touch:h-9";
export const BTN_PRIMARY = `${BTN} ${BTN_MD} bg-w-action text-w-onaction hover:bg-w-action-hover`;
export const BTN_SECONDARY = `${BTN} ${BTN_MD} bg-w-card text-w-text hover:bg-w-sand`;
export const BTN_PRIMARY_SM = `${BTN} ${BTN_SM} bg-w-action text-w-onaction hover:bg-w-action-hover`;
export const BTN_SECONDARY_SM = `${BTN} ${BTN_SM} bg-w-card text-w-text hover:bg-w-sand`;
export const BTN_DANGER = `${BTN} ${BTN_MD} bg-w-rose text-w-danger hover:bg-w-coral/30`;
export const BTN_DANGER_SM = `${BTN} ${BTN_SM} bg-w-rose text-w-danger hover:bg-w-coral/30`;
export const BTN_GHOST = `inline-flex h-8 items-center justify-center gap-1.5 whitespace-nowrap rounded-md px-2.5 text-w-sm font-medium text-w-text2 transition-[transform,opacity,background-color,color] ${EASE} active:scale-[0.98] motion-reduce:active:scale-100 hover:bg-w-sand hover:text-w-text disabled:pointer-events-none disabled:opacity-50 touch:h-10 ${FOCUS}`;
export const BTN_GHOST_SM = `inline-flex h-7 items-center justify-center gap-1.5 whitespace-nowrap rounded-md px-2 text-w-xs font-medium text-w-text2 transition-[transform,opacity,background-color,color] ${EASE} active:scale-[0.98] motion-reduce:active:scale-100 hover:bg-w-sand hover:text-w-text disabled:pointer-events-none disabled:opacity-50 touch:h-9 ${FOCUS}`;
export const BTN_SECONDARY_DANGER = `${BTN} ${BTN_MD} bg-w-card text-w-danger hover:bg-w-rose`;
export const BTN_SECONDARY_DANGER_SM = `${BTN} ${BTN_SM} bg-w-card text-w-danger hover:bg-w-rose`;
export const BTN_DANGER_GHOST = `inline-flex h-8 items-center justify-center gap-1.5 whitespace-nowrap rounded-md px-2.5 text-w-sm font-medium text-w-danger transition-[transform,opacity,background-color,color] ${EASE} active:scale-[0.98] motion-reduce:active:scale-100 hover:bg-w-rose disabled:pointer-events-none disabled:opacity-50 touch:h-10 ${FOCUS}`;
export const BTN_DANGER_GHOST_SM = `inline-flex h-7 items-center justify-center gap-1.5 whitespace-nowrap rounded-md px-2 text-w-xs font-medium text-w-danger transition-[transform,opacity,background-color,color] ${EASE} active:scale-[0.98] motion-reduce:active:scale-100 hover:bg-w-rose disabled:pointer-events-none disabled:opacity-50 touch:h-9 ${FOCUS}`;
export const ICON_BTN_MD = `${CHUNKY} grid h-8 w-8 shrink-0 place-items-center bg-w-card text-w-text hover:bg-w-sand touch:h-10 touch:w-10`;
export const ICON_BTN = `${CHUNKY} grid h-7 w-7 shrink-0 place-items-center bg-w-card text-w-text hover:bg-w-sand touch:h-10 touch:w-10`;

export const VIEW_BAR = "relative flex h-12 shrink-0 items-center gap-2 border-b border-w-line px-3";
export const BAR_SEARCH = "w-44 min-w-24 shrink @4xl:w-52";
export const SIDEBAR_BAR = "sticky top-0 z-10 flex h-12 shrink-0 items-center gap-2 bg-w-paper px-3 shadow-[inset_0_0_0_100vmax_rgb(var(--w-sand)/0.5)]";
export const TABS =
  "relative flex h-12 shrink-0 items-center gap-1 overflow-x-auto border-b border-w-line bg-w-sand/25 px-3 scrollbar-none [&::-webkit-scrollbar]:hidden [&:has(>[data-glide=tabs])>[aria-selected=true]]:after:bg-transparent";
export const VIEW_TABS = `${TABS} group-data-tabs/app:bg-transparent`;
export const TAB = `relative flex shrink-0 self-stretch items-center gap-1.5 whitespace-nowrap rounded-t-md px-2.5 py-0 touch:px-3.5 text-w-sm font-medium transition-colors after:absolute after:inset-x-2 after:bottom-0 after:h-[0.15625rem] after:rounded-t-sm after:transition-colors ${EASE} ${FOCUS} focus-visible:ring-inset focus-visible:ring-offset-0`;
export const TAB_ON = "bg-w-paper/75 font-semibold text-w-strong after:bg-w-teal [&_svg]:text-w-link";
export const TAB_OFF = "text-w-muted after:bg-transparent hover:bg-w-paper/40 hover:text-w-text hover:after:bg-w-line2";
export const TAB_LABEL = "sr-only @xl:not-sr-only";
export const TAB_COUNT = "grid h-4.5 min-w-4.5 place-items-center rounded-[0.3rem] bg-w-sand px-1.5 text-w-3xs font-semibold tabular-nums text-w-text2";

export const SEGMENT = "inline-flex rounded-md border-2 border-w-ink bg-w-field p-0.5 shadow-[0_2px_0_rgb(var(--w-ink))] ring-1 ring-inset ring-w-line2/45";
export const SEGMENT_ITEM = `whitespace-nowrap rounded-md px-2.5 py-1 text-w-xs font-semibold ${FOCUS} focus-visible:ring-offset-0`;
export const SEGMENT_ON = "bg-w-invert text-w-oninvert";
export const SEGMENT_OFF = "text-w-text2 hover:bg-w-sand hover:text-w-text";

export const PILL = "inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded-[0.3rem] border px-1.5 py-0.75 text-w-2xs font-semibold leading-none [&_svg]:shrink-0";
export const PILL_NEUTRAL = `${PILL} border-w-line2 bg-w-field text-w-text2`;
export const PILL_INK = `${PILL} border-w-ink bg-w-invert text-w-oninvert`;
export const PILL_OK = `${PILL} border-w-ok/55 bg-w-mint text-w-ok`;
export const PILL_WARN = `${PILL} border-w-warn/55 bg-w-lemon text-w-warn`;
export const PILL_DANGER = `${PILL} border-w-danger/55 bg-w-rose text-w-danger`;
export const PILL_INFO = `${PILL} border-w-teal/55 bg-w-aqua text-w-link`;

export const BAR_CHIP = `bg-w-paper hover:bg-w-sand ${CHUNKY}`;
export const BAR_ICON = `grid h-8 w-8 shrink-0 place-items-center text-w-text ${BAR_CHIP}`;
export const HUD_GROUP = `flex items-stretch divide-x-2 divide-w-line overflow-hidden rounded-md bg-w-paper text-w-text ${LIFT}`;
export const BADGE =
  "absolute -right-2 -top-2 grid h-5 min-w-5 place-items-center rounded-md border border-w-ink bg-w-alert px-1 text-w-2xs font-bold tabular-nums text-w-onalert animate-w-pop motion-reduce:animate-none";
export const TAG_X = "inline-grid min-w-5.5 place-items-center rounded-[0.3rem] border border-w-ink bg-w-invert px-1 py-0.5 font-mono text-w-3xs font-bold leading-none tabular-nums text-w-oninvert";
export const PIXEL = "font-(family-name:--font-pixel) font-medium tracking-[0.01em]";

export const TITLE = "truncate text-w-lg font-semibold leading-tight text-w-strong";

export const FIELD = "rounded-md border border-w-line2 bg-w-field text-w-text shadow-[inset_0_1px_1px_rgb(var(--w-ink)/0.05)] transition-[border-color,box-shadow] duration-150 ease-w-out hover:border-w-faint/70";
export const FIELD_FOCUS = "focus-visible:border-w-teal focus-visible:shadow-[0_0_0_3px_rgb(var(--w-teal)/0.2)] focus-visible:hover:border-w-teal";
export const FIELD_FOCUS_WITHIN = "focus-within:border-w-teal focus-within:shadow-[0_0_0_3px_rgb(var(--w-teal)/0.2)] focus-within:hover:border-w-teal";
export const INPUT = `h-8 min-h-8 min-w-0 flex-1 px-2.5 py-1 text-w-sm leading-5 outline-hidden placeholder:text-w-faint disabled:opacity-60 touch:h-10 ${FIELD} ${FIELD_FOCUS}`;
export const INPUT_SM = `h-7 min-h-7 min-w-0 flex-1 px-2 py-0.5 text-w-xs leading-4 outline-hidden placeholder:text-w-faint disabled:opacity-60 touch:h-9 ${FIELD} ${FIELD_FOCUS}`;
export const CARD = `rounded-lg bg-w-card transition-[transform,opacity] ${EASE} ${LIFT}`;

export const SURFACE = "rounded-xl border border-w-line bg-w-card/70";
export const MEDIA_FRAME =
  "relative overflow-hidden rounded-xl shadow-[0_1px_2px_var(--w-media-shadow-near),0_6px_18px_-4px_var(--w-media-shadow-far)] after:pointer-events-none after:absolute after:inset-0 after:rounded-[inherit] after:shadow-[inset_0_0_0_1px_var(--w-media-edge)]";
export const MEDIA_FRAME_INTERACTIVE =
  `${MEDIA_FRAME} transition-shadow ${EASE} hover:shadow-[0_2px_4px_var(--w-media-shadow-near),0_10px_26px_-6px_var(--w-media-shadow-hover)] hover:after:shadow-[inset_0_0_0_1px_var(--w-media-edge-hover)]`;
export const ITEM_CARD =
  "rounded-lg border-2 border-w-line2 bg-w-card shadow-[0_2px_0_rgb(var(--w-line2))] transition-[transform,translate,border-color,box-shadow,background-color] duration-200 ease-w-out hover:-translate-y-0.5 hover:border-w-ink hover:bg-w-paper hover:shadow-[0_4px_0_rgb(var(--w-ink)/0.85)] active:translate-y-0 active:shadow-[0_1px_0_rgb(var(--w-ink)/0.85)] motion-reduce:transition-colors motion-reduce:hover:translate-y-0";
export const CHAT_CARD = "@container/chatcard my-1.5 flex w-full max-w-[min(100%,32rem)] items-start gap-2.5 rounded-lg border border-w-line2 bg-w-card/95 px-3.5 py-3 text-left shadow-[0_1px_0_rgb(var(--w-line2)/0.75)]";
export const CHAT_CARD_ICON = "grid h-7 w-7 shrink-0 @max-xs/chatcard:hidden place-items-center rounded-md border border-w-line bg-w-paper text-w-strong";
export const CHAT_CARD_TITLE = "block text-w-sm font-semibold leading-snug text-w-strong";
export const CHAT_CARD_TEXT = "mt-0.5 block text-w-xs leading-relaxed text-w-text2";
export const CHAT_CARD_ACTIONS = "mt-2.5 flex flex-wrap items-center gap-1.5";
export const CHAT_CARD_LINK = `inline-flex h-7 items-center rounded-md px-2 text-w-xs font-semibold text-w-muted transition-colors hover:bg-w-sand hover:text-w-strong touch:h-9 ${FOCUS}`;
export const SECTION_TITLE = "text-w-sm font-semibold text-w-strong";
export const COUNT = "inline-grid h-5 min-w-5 place-items-center rounded-[0.3rem] bg-w-sand px-1.5 text-w-2xs font-semibold tabular-nums text-w-muted";
export const UNREAD = "inline-grid h-4.5 min-w-4.5 shrink-0 place-items-center rounded-[0.3rem] bg-w-alert px-1 text-w-3xs font-bold tabular-nums text-w-onalert";

export const SIDEBAR = "bg-w-sand/50";
export const NAV_HEADING = "mb-1.5 flex items-center gap-2 px-2.5 text-w-xs font-semibold tracking-[0.02em] text-w-text2";
export const NAV_ITEM = `relative flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-w-sm ${FOCUS} focus-visible:ring-offset-0`;
export const NAV_ON = "bg-w-paper font-semibold text-w-strong ring-1 ring-inset ring-w-line2";
export const NAV_OFF = "nav-off font-medium text-w-text2 hover:bg-w-paper/60 hover:text-w-text";
export const NAV_GLIDE = "relative [&_.nav-off:hover]:bg-transparent";
export const NAV_PILL = "rounded-lg bg-w-paper/70";

export const SCRIM = "fixed inset-0 grid place-items-center bg-w-scrim/55 p-3 max-md:place-items-end max-md:p-0 max-md:pt-10";
export const SCRIM_PHONE = "max-md:items-end max-md:p-0 max-md:pt-10";
export const SHEET_PHONE =
  "w-sheet max-md:max-h-[calc(100svh-2.5rem)] max-md:max-w-none max-md:rounded-b-none max-md:rounded-t-[1.25rem] max-md:border-x-2 max-md:border-b-0 max-md:border-t-2 max-md:pb-[max(1rem,env(safe-area-inset-bottom))] max-md:shadow-[0_-12px_40px_-12px_rgb(0_0_0/0.45)] max-md:before:mx-auto max-md:before:mt-2 max-md:before:mb-1 max-md:before:block max-md:before:h-1.5 max-md:before:w-10 max-md:before:shrink-0 max-md:before:rounded-full max-md:before:bg-w-line2 max-md:before:content-['']";
export const CENTER_CARD = "w-full origin-center overflow-y-auto rounded-xl border border-w-line2 bg-w-paper text-w-text shadow-[0_24px_64px_-32px_rgb(var(--w-ink)/0.55)]";
export const MODAL =
  `w-full origin-center overflow-y-auto rounded-xl border border-w-line2 bg-w-paper text-w-text shadow-[0_24px_64px_-32px_rgb(var(--w-ink)/0.55)] ${SHEET_PHONE}`;
