"use client";

import { useEffect, useState } from "react";
import { cn } from "@/lib/utils";

const ROW = { height: "round(1.2em, 1px)", lineHeight: "round(1.2em, 1px)" };
const DIGITS = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

export function RollingNumber({ value, intro = false, className }: { value: string; intro?: boolean; className?: string }) {
  const [shown, setShown] = useState(() => (intro ? value.replace(/\d/g, "0") : value));
  useEffect(() => {
    const frame = requestAnimationFrame(() => setShown(value));
    return () => cancelAnimationFrame(frame);
  }, [value]);
  const chars = [...shown];
  return (
    <span className={cn("relative inline-flex tabular-nums", className)}>
      <span className="sr-only">{value}</span>
      <span aria-hidden className="inline-flex">
        {chars.map((c, i) => {
          const key = chars.length - i;
          if (!/\d/.test(c))
            return (
              <span key={`s${key}`} className="inline-block">
                {c}
              </span>
            );
          return (
            <span key={`d${key}`} className="relative inline-block overflow-hidden" style={ROW}>
              <span className="invisible">0</span>
              <span
                className={cn("absolute inset-x-0 top-0 flex flex-col transition-transform ease-w-out motion-reduce:transition-none", intro ? "duration-700" : "duration-300")}
                style={{ transform: `translateY(-${Number(c) * 10}%)` }}
              >
                {DIGITS.map((d) => (
                  <span key={d} className="block text-center" style={ROW}>
                    {d}
                  </span>
                ))}
              </span>
            </span>
          );
        })}
      </span>
    </span>
  );
}
