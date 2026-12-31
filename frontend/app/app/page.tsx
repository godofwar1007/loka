import type { Metadata } from "next";
import { Pixelify_Sans } from "next/font/google";
import { WorldLoader } from "@/components/world/world-loader";

const pixel = Pixelify_Sans({
  subsets: ["latin"],
  weight: ["400", "500", "600"],
  variable: "--font-pixel",
  display: "swap",
});

export const metadata: Metadata = {
  title: { absolute: "Loka" },
  description: "Your workspace in Loka, where your agents live, work and handle tasks.",
  robots: { index: false, follow: false },
};

export default function WorldPage() {
  return (
    <div data-world className={`${pixel.variable} tabular-nums [--shell-bottom:calc(4.25rem+env(safe-area-inset-bottom))] [--shell-left:0rem] [--shell-top:env(safe-area-inset-top,0px)] md:[--shell-bottom:0rem] md:[--shell-left:5rem] lg:[--shell-top:3.25rem]`}>
      <style>{`:root{--font-pixel:${pixel.style.fontFamily}}`}</style>
      <WorldLoader />
    </div>
  );
}
