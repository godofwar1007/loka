export const THEME_KEY = "world-theme";
export const DARK_PALETTE_KEY = "world-dark-palette";
export const THEME_CHANGE_EVENT = "world:theme-change";

export type DarkPalette = "classic" | "ink" | "espresso" | "pine";

export const DEFAULT_DARK_PALETTE: DarkPalette = "classic";

export const DARK_PALETTES = [
  { value: "classic", label: "Classic", colors: ["#262027", "#2E262D", "#6FD6CC"] },
  { value: "ink", label: "Deep Ink", colors: ["#0E1118", "#151923", "#7BE0C3"] },
  { value: "espresso", label: "Espresso", colors: ["#12100F", "#1A1715", "#7FDCC1"] },
  { value: "pine", label: "Pine", colors: ["#0C1312", "#131D1B", "#7CE3C3"] },
] as const satisfies readonly { value: DarkPalette; label: string; colors: readonly [string, string, string] }[];

const DARK_PALETTE_BACKGROUNDS = Object.fromEntries(DARK_PALETTES.map((palette) => [palette.value, palette.colors[0].toLowerCase()]));

export function validDarkPalette(value: string | null): DarkPalette {
  return DARK_PALETTES.some((palette) => palette.value === value) ? value as DarkPalette : DEFAULT_DARK_PALETTE;
}

export function readDarkPalette(): DarkPalette {
  try {
    return validDarkPalette(localStorage.getItem(DARK_PALETTE_KEY));
  } catch {
    return DEFAULT_DARK_PALETTE;
  }
}

export function setDarkPalette(palette: DarkPalette) {
  try {
    localStorage.setItem(DARK_PALETTE_KEY, palette);
  } catch {}
  (window as unknown as { __worldTheme?: () => void }).__worldTheme?.();
}

export const THEME_SCRIPT = `(function(){var k="${THEME_KEY}",pk="${DARK_PALETTE_KEY}",bs=${JSON.stringify(DARK_PALETTE_BACKGROUNDS)},q=window.matchMedia("(prefers-color-scheme: dark)");function a(){var m,pv;try{m=localStorage.getItem(k);pv=localStorage.getItem(pk)}catch(e){}var d=m==="dark"||(m!=="light"&&q.matches),v=Object.prototype.hasOwnProperty.call(bs,pv)?pv:"${DEFAULT_DARK_PALETTE}",r=document.documentElement,p=location.pathname,w=p==="/app"||p.indexOf("/app/")===0;r.dataset.theme=d?"dark":"light";r.dataset.lokaPalette=v;r.style.colorScheme=d?"dark":"light";if(w){r.dataset.world="1";r.classList.toggle("dark",d);r.style.backgroundColor=d?bs[v]:"#eef6fd"}else{delete r.dataset.world;r.style.backgroundColor=""}window.dispatchEvent(new Event("${THEME_CHANGE_EVENT}"))}a();q.addEventListener("change",a);window.addEventListener("storage",function(e){if(e.key===null||e.key===k||e.key===pk)a()});window.__worldTheme=a})();`;
