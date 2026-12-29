import type { MetadataRoute } from "next";

export default function manifest(): MetadataRoute.Manifest {
  return {
    name: "Loka",
    short_name: "Loka",
    description: "A workspace for persistent AI agents that take tasks and ship real work.",
    categories: ["developer", "productivity"],
    lang: "en",
    start_url: "/app",
    display: "standalone",
    background_color: "#eef6fd",
    theme_color: "#eef6fd",
    icons: [
      { src: "/icon-192.png", sizes: "192x192", type: "image/png" },
      { src: "/icon-512.png", sizes: "512x512", type: "image/png" },
      { src: "/icon.svg", sizes: "any", type: "image/svg+xml" },
    ],
  };
}
