"use client";

import { WorldError } from "@/components/world/world-error";

export default function Error({ error, reset }: { error: Error & { digest?: string }; reset: () => void }) {
  return <WorldError error={error} reset={reset} />;
}
