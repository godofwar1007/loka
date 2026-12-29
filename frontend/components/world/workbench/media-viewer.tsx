"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { BufferGeometry, Group, Material, Object3D, Texture } from "three";
import { ArrowsClockwise, ArrowsOutSimple, Cube, FileAudio, FilePdf, FilmStrip, GridFour, ImageSquare, MagnifyingGlassMinus, MagnifyingGlassPlus, Polygon, SunDim } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { Shimmer } from "@/components/world/shimmer";
import { VideoPlayer } from "../video-player";

export type MediaKind = "image" | "model" | "audio" | "video" | "pdf";

const MIME_BY_EXT: Record<string, string> = {
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  webp: "image/webp",
  gif: "image/gif",
  avif: "image/avif",
  bmp: "image/bmp",
  ico: "image/x-icon",
  tiff: "image/tiff",
  tif: "image/tiff",
  svg: "image/svg+xml",
  glb: "model/gltf-binary",
  gltf: "model/gltf+json",
  mp3: "audio/mpeg",
  wav: "audio/wav",
  ogg: "audio/ogg",
  m4a: "audio/mp4",
  flac: "audio/flac",
  aac: "audio/aac",
  mp4: "video/mp4",
  webm: "video/webm",
  mov: "video/quicktime",
  m4v: "video/x-m4v",
  pdf: "application/pdf",
};

const EXT_KIND: Record<string, MediaKind> = {
  png: "image",
  jpg: "image",
  jpeg: "image",
  webp: "image",
  gif: "image",
  avif: "image",
  bmp: "image",
  ico: "image",
  tiff: "image",
  tif: "image",
  svg: "image",
  glb: "model",
  gltf: "model",
  mp3: "audio",
  wav: "audio",
  ogg: "audio",
  m4a: "audio",
  flac: "audio",
  aac: "audio",
  mp4: "video",
  webm: "video",
  mov: "video",
  m4v: "video",
  pdf: "pdf",
};

function extOf(path: string): string {
  const base = path.split("/").pop() ?? path;
  const dot = base.lastIndexOf(".");
  return dot >= 0 ? base.slice(dot + 1).toLowerCase() : "";
}

export function fileMediaKind(path: string): MediaKind | null {
  return EXT_KIND[extOf(path)] ?? null;
}

export function isTextAndPreviewable(path: string): boolean {
  const ext = extOf(path);
  return ext === "svg" || ext === "gltf";
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(bytes < 10 * 1024 ? 1 : 0)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function decodeBase64(b64: string): Uint8Array<ArrayBuffer> {
  const raw = atob(b64);
  const buffer = new ArrayBuffer(raw.length);
  const out = new Uint8Array(buffer);
  for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
  return out;
}

function useMediaBytes(data: string | null | undefined, text: string | null | undefined): Uint8Array<ArrayBuffer> | null {
  return useMemo(() => {
    if (data) {
      try {
        return decodeBase64(data);
      } catch {
        return null;
      }
    }
    if (typeof text === "string") {
      const encoded = new TextEncoder().encode(text);
      const copy = new ArrayBuffer(encoded.byteLength);
      new Uint8Array(copy).set(encoded);
      return new Uint8Array(copy);
    }
    return null;
  }, [data, text]);
}

function useMediaObjectUrl(path: string, bytes: Uint8Array<ArrayBuffer> | null): string | null {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    if (!bytes) {
      setUrl(null);
      return;
    }
    const mime = MIME_BY_EXT[extOf(path)] ?? "application/octet-stream";
    const next = URL.createObjectURL(new Blob([bytes], { type: mime }));
    setUrl(next);
    return () => URL.revokeObjectURL(next);
  }, [path, bytes]);
  return url;
}

function ImageViewer({ path, url, size, empty }: { path: string; url: string; size: number; empty: boolean }) {
  const [zoom, setZoom] = useState<number>(1);
  const [fit, setFit] = useState(true);
  const [backdrop, setBackdrop] = useState<"checker" | "dark" | "paper">("checker");
  const [pixelated, setPixelated] = useState(() => extOf(path) === "png" || extOf(path) === "ico");
  const [dims, setDims] = useState<{ w: number; h: number } | null>(null);
  const [broken, setBroken] = useState(false);
  const [pan, setPan] = useState({ x: 0, y: 0 });
  const [dragging, setDragging] = useState(false);
  const viewportRef = useRef<HTMLDivElement>(null);
  const dragOrigin = useRef<{ sx: number; sy: number; px: number; py: number } | null>(null);

  useEffect(() => {
    setFit(true);
    setZoom(1);
    setPan({ x: 0, y: 0 });
    setDims(null);
    setBroken(false);
    setPixelated(extOf(path) === "png" || extOf(path) === "ico");
  }, [path, url]);

  const computeFitZoom = useCallback(
    (natural?: { w: number; h: number }) => {
      const box = viewportRef.current?.getBoundingClientRect();
      const target = natural ?? dims;
      if (!box || !target || !target.w || !target.h) return 1;
      const pad = 48;
      const ratio = Math.min((box.width - pad) / target.w, (box.height - pad) / target.h);
      return Math.max(0.05, Math.min(8, Math.round(ratio * 100) / 100));
    },
    [dims],
  );

  const zoomTo = (next: number) => {
    setFit(false);
    setZoom(Math.max(0.05, Math.min(16, Math.round(next * 100) / 100)));
  };

  const resetFit = () => {
    setFit(true);
    setPan({ x: 0, y: 0 });
    setZoom(computeFitZoom());
  };

  const displayedZoom = fit ? computeFitZoom() : zoom;

  return (
    <div className="flex h-full min-h-0 flex-col bg-w-term-bg text-w-term-text select-none">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-w-term-line bg-w-term-bar px-3 py-1.5 text-w-xs text-w-term-dim">
        <div className="flex items-center gap-2">
          <ImageSquare size={14} className="text-w-term-cursor" />
          <span className="tabular-nums text-w-term-text">{dims ? `${dims.w} x ${dims.h}` : "Image"}</span>
          <span>{formatBytes(size)}</span>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <div className="flex items-center overflow-hidden rounded-md border border-w-term-line bg-w-term-bg">
            <button type="button" title="Zoom out" onClick={() => zoomTo(displayedZoom / 1.25)} className="px-1.5 py-1 hover:bg-w-term-raise hover:text-w-term-text">
              <MagnifyingGlassMinus size={13} />
            </button>
            <button type="button" onClick={resetFit} className="min-w-[3.4rem] border-x border-w-term-line px-2 py-0.5 tabular-nums text-w-term-text hover:bg-w-term-raise">
              {fit ? "Fit" : `${Math.round(displayedZoom * 100)}%`}
            </button>
            <button type="button" title="Zoom in" onClick={() => zoomTo(displayedZoom * 1.25)} className="px-1.5 py-1 hover:bg-w-term-raise hover:text-w-term-text">
              <MagnifyingGlassPlus size={13} />
            </button>
          </div>
          <button
            type="button"
            onClick={() => {
              setFit(false);
              setPan({ x: 0, y: 0 });
              setZoom(1);
            }}
            className={cn("rounded-md border border-w-term-line px-2 py-0.5 tabular-nums hover:bg-w-term-raise", !fit && Math.abs(displayedZoom - 1) < 0.01 ? "bg-w-term-line text-w-term-text" : "")}
          >
            1:1
          </button>
          <button
            type="button"
            aria-pressed={pixelated}
            onClick={() => setPixelated((v) => !v)}
            className={cn("rounded-md border border-w-term-line px-2 py-0.5", pixelated ? "bg-w-term-line text-w-term-text" : "hover:bg-w-term-raise")}
          >
            Crisp
          </button>
          <div className="flex overflow-hidden rounded-md border border-w-term-line">
            {(["checker", "dark", "paper"] as const).map((bg) => (
              <button
                key={bg}
                type="button"
                aria-pressed={backdrop === bg}
                onClick={() => setBackdrop(bg)}
                className={cn("px-2 py-0.5 capitalize", backdrop === bg ? "bg-w-term-line text-w-term-text" : "hover:bg-w-term-raise")}
              >
                {bg === "checker" ? "Grid" : bg === "dark" ? "Dark" : "Light"}
              </button>
            ))}
          </div>
        </div>
      </div>

      <div
        ref={viewportRef}
        onWheel={(e) => {
          e.preventDefault();
          const factor = e.deltaY < 0 ? 1.12 : 1 / 1.12;
          zoomTo(displayedZoom * factor);
        }}
        onPointerDown={(e) => {
          if (e.button !== 0) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          setDragging(true);
          dragOrigin.current = { sx: e.clientX, sy: e.clientY, px: pan.x, py: pan.y };
        }}
        onPointerMove={(e) => {
          const origin = dragOrigin.current;
          if (!origin) return;
          setPan({ x: origin.px + (e.clientX - origin.sx), y: origin.py + (e.clientY - origin.sy) });
        }}
        onPointerUp={() => {
          dragOrigin.current = null;
          setDragging(false);
        }}
        onDoubleClick={resetFit}
        className={cn(
          "relative flex min-h-0 flex-1 items-center justify-center overflow-hidden",
          dragging ? "cursor-grabbing" : "cursor-grab",
          backdrop === "dark" && "bg-[#141416]",
          backdrop === "paper" && "bg-[#f5f2eb]",
        )}
        style={
          backdrop === "checker"
            ? {
                backgroundColor: "#1b1b1e",
                backgroundImage:
                  "linear-gradient(45deg, #242429 25%, transparent 25%), linear-gradient(-45deg, #242429 25%, transparent 25%), linear-gradient(45deg, transparent 75%, #242429 75%), linear-gradient(-45deg, transparent 75%, #242429 75%)",
                backgroundSize: "16px 16px",
                backgroundPosition: "0 0, 0 8px, 8px -8px, -8px 0",
              }
            : undefined
        }
      >
        {empty || broken ? (
          <p className="px-6 text-center text-w-sm text-w-term-dim">
            {empty ? "Empty image file. Add image content to preview." : "Could not preview this image."}
          </p>
        ) : (
          <img
            src={url}
            alt={path}
            draggable={false}
            onLoad={(e) => {
              const img = e.currentTarget;
              if (img.naturalWidth && img.naturalHeight) {
                const nextDims = { w: img.naturalWidth, h: img.naturalHeight };
                setDims(nextDims);
                if (fit) setZoom(computeFitZoom(nextDims));
              }
            }}
            onError={() => setBroken(true)}
            className="max-w-none shadow-[0_6px_28px_rgba(0,0,0,0.38)]"
            style={{
              transform: `translate3d(${pan.x}px, ${pan.y}px, 0) scale(${displayedZoom})`,
              imageRendering: pixelated ? "pixelated" : "auto",
            }}
          />
        )}
      </div>
    </div>
  );
}

function ModelViewer({ path, bytes, size }: { path: string; bytes: Uint8Array<ArrayBuffer>; size: number }) {
  const hostRef = useRef<HTMLDivElement>(null);
  const resetRef = useRef<(() => void) | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [stats, setStats] = useState<{ meshes: number; triangles: number } | null>(null);
  const [wireframe, setWireframe] = useState(false);
  const [grid, setGrid] = useState(true);
  const [spin, setSpin] = useState(false);
  const [backdrop, setBackdrop] = useState<"studio" | "paper">("studio");
  const controlsState = useRef({ wireframe, grid, spin, backdrop });
  controlsState.current = { wireframe, grid, spin, backdrop };
  const applyFlagsRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    applyFlagsRef.current?.();
  }, [wireframe, grid, spin, backdrop]);

  useEffect(() => {
    const container = hostRef.current;
    if (!container) return;
    let cancelled = false;
    let raf = 0;
    let cleanup = () => {};

    setLoading(true);
    setError(null);
    setStats(null);

    void (async () => {
      try {
        const [THREE, { GLTFLoader }, { OrbitControls }, { RoomEnvironment }] = await Promise.all([
          import("three"),
          import("three/examples/jsm/loaders/GLTFLoader.js"),
          import("three/examples/jsm/controls/OrbitControls.js"),
          import("three/examples/jsm/environments/RoomEnvironment.js"),
        ]);
        if (cancelled) return;

        const width = Math.max(1, container.clientWidth);
        const height = Math.max(1, container.clientHeight);
        const renderer = new THREE.WebGLRenderer({ antialias: true, alpha: false });
        renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
        renderer.setSize(width, height);
        renderer.toneMapping = THREE.ACESFilmicToneMapping;
        renderer.toneMappingExposure = 1.05;
        container.innerHTML = "";
        container.appendChild(renderer.domElement);

        const scene = new THREE.Scene();
        const pmrem = new THREE.PMREMGenerator(renderer);
        const roomEnv = new RoomEnvironment();
        const envTex = pmrem.fromScene(roomEnv, 0.04).texture;
        roomEnv.dispose();
        scene.environment = envTex;

        const keyLight = new THREE.DirectionalLight(0xffffff, 1.35);
        keyLight.position.set(4, 7, 5);
        const rimLight = new THREE.DirectionalLight(0xdbeafe, 0.55);
        rimLight.position.set(-5, 3, -4);
        scene.add(keyLight, rimLight, new THREE.AmbientLight(0xffffff, 0.35));

        const camera = new THREE.PerspectiveCamera(42, width / height, 0.01, 1000);
        const controls = new OrbitControls(camera, renderer.domElement);
        controls.enableDamping = true;
        controls.dampingFactor = 0.08;

        const gridHelper = new THREE.GridHelper(8, 16, 0x3b3b44, 0x26262c);
        scene.add(gridHelper);

        const disposeObject3D = (object: Object3D) => {
          const geoSet = new Set<BufferGeometry>();
          const matSet = new Set<Material>();
          const texSet = new Set<Texture>();
          object.traverse((obj) => {
            if ("geometry" in obj && obj.geometry && typeof (obj.geometry as BufferGeometry).dispose === "function") {
              geoSet.add(obj.geometry as BufferGeometry);
            }
            if ("material" in obj && obj.material) {
              const raw = obj.material as Material | Material[];
              const mats = Array.isArray(raw) ? raw : [raw];
              for (const mat of mats) {
                if (!mat || typeof mat.dispose !== "function") continue;
                matSet.add(mat);
                for (const val of Object.values(mat)) {
                  if (val && typeof val === "object" && "isTexture" in val && typeof (val as Texture).dispose === "function") {
                    texSet.add(val as Texture);
                  }
                }
              }
            }
          });
          for (const t of texSet) t.dispose();
          for (const m of matSet) m.dispose();
          for (const g of geoSet) g.dispose();
        };

        let root: Object3D | null = null;
        let ro: ResizeObserver | null = null;
        let onControlsStart: (() => void) | null = null;
        let onControlsChange: (() => void) | null = null;
        let onControlsEnd: (() => void) | null = null;
        let onVisibility: (() => void) | null = null;
        let disposed = false;

        cleanup = () => {
          if (disposed) return;
          disposed = true;
          if (raf) {
            cancelAnimationFrame(raf);
            raf = 0;
          }
          if (onVisibility) document.removeEventListener("visibilitychange", onVisibility);
          if (onControlsStart) controls.removeEventListener("start", onControlsStart);
          if (onControlsChange) controls.removeEventListener("change", onControlsChange);
          if (onControlsEnd) controls.removeEventListener("end", onControlsEnd);
          ro?.disconnect();
          resetRef.current = null;
          applyFlagsRef.current = null;
          controls.dispose();
          if (root) {
            scene.remove(root);
            disposeObject3D(root);
            root = null;
          }
          gridHelper.geometry.dispose();
          if (Array.isArray(gridHelper.material)) gridHelper.material.forEach((m) => m.dispose());
          else gridHelper.material.dispose();
          envTex.dispose();
          pmrem.dispose();
          renderer.dispose();
          container.innerHTML = "";
        };

        const loader = new GLTFLoader();
        const buffer = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);

        const gltf = await new Promise<{ scene: Group }>((resolve, reject) => {
          loader.parse(buffer, "", resolve, reject);
        });
        if (cancelled || disposed) {
          disposeObject3D(gltf.scene);
          cleanup();
          return;
        }

        root = gltf.scene;
        const box = new THREE.Box3().setFromObject(root);
        const center = box.getCenter(new THREE.Vector3());
        const sizeVec = box.getSize(new THREE.Vector3());
        const maxDim = Math.max(sizeVec.x, sizeVec.y, sizeVec.z, 0.001);
        const scale = 2.4 / maxDim;
        root.scale.setScalar(scale);
        root.position.set(-center.x * scale, -box.min.y * scale, -center.z * scale);
        scene.add(root);

        let meshes = 0;
        let triangles = 0;
        const materials = new Set<Material>();

        root.traverse((obj) => {
          if (obj instanceof THREE.Mesh) {
            meshes += 1;
            const geo = obj.geometry;
            if (geo.index) triangles += geo.index.count / 3;
            else if (geo.attributes.position) triangles += geo.attributes.position.count / 3;
            const mats = Array.isArray(obj.material) ? obj.material : [obj.material];
            for (const mat of mats) {
              if (mat) materials.add(mat);
            }
          }
        });
        setStats({ meshes, triangles: Math.round(triangles) });

        let interacting = false;
        const lastCam = new THREE.Vector3();
        const lastTarget = new THREE.Vector3();
        const lastQuat = new THREE.Quaternion();

        const tick = () => {
          raf = 0;
          if (cancelled || disposed || document.visibilityState !== "visible") return;
          lastCam.copy(camera.position);
          lastTarget.copy(controls.target);
          lastQuat.copy(camera.quaternion);
          controls.update();
          renderer.render(scene, camera);
          const moved =
            lastCam.distanceToSquared(camera.position) > 1e-8 ||
            lastTarget.distanceToSquared(controls.target) > 1e-8 ||
            1 - Math.abs(lastQuat.dot(camera.quaternion)) > 1e-8;
          if (controlsState.current.spin || interacting || moved) {
            raf = requestAnimationFrame(tick);
          }
        };

        const schedule = () => {
          if (cancelled || disposed || raf !== 0 || document.visibilityState !== "visible") return;
          raf = requestAnimationFrame(tick);
        };

        const fittedBox = new THREE.Box3().setFromObject(root);
        const target = fittedBox.getCenter(new THREE.Vector3());
        const fitCamera = () => {
          controls.target.copy(target);
          camera.position.set(target.x + 2.8, target.y + 1.9, target.z + 3.2);
          camera.near = 0.02;
          camera.far = 200;
          camera.updateProjectionMatrix();
          controls.update();
          schedule();
        };
        fitCamera();
        resetRef.current = fitCamera;

        const applyFlags = () => {
          const flags = controlsState.current;
          scene.background = new THREE.Color(flags.backdrop === "studio" ? 0x17171a : 0xf4efe6);
          gridHelper.visible = flags.grid;
          controls.autoRotate = flags.spin;
          controls.autoRotateSpeed = 1.8;
          for (const mat of materials) {
            if ("wireframe" in mat) (mat as { wireframe: boolean }).wireframe = flags.wireframe;
          }
          schedule();
        };
        applyFlags();
        applyFlagsRef.current = applyFlags;

        onControlsStart = () => {
          interacting = true;
          schedule();
        };
        onControlsChange = () => {
          schedule();
        };
        onControlsEnd = () => {
          interacting = false;
          schedule();
        };
        onVisibility = () => {
          if (document.visibilityState === "visible") {
            schedule();
          } else if (raf) {
            cancelAnimationFrame(raf);
            raf = 0;
          }
        };
        controls.addEventListener("start", onControlsStart);
        controls.addEventListener("change", onControlsChange);
        controls.addEventListener("end", onControlsEnd);
        document.addEventListener("visibilitychange", onVisibility);

        ro = new ResizeObserver(() => {
          const w = Math.max(1, container.clientWidth);
          const h = Math.max(1, container.clientHeight);
          camera.aspect = w / h;
          camera.updateProjectionMatrix();
          renderer.setSize(w, h);
          schedule();
        });
        ro.observe(container);

        setLoading(false);
        schedule();
      } catch {
        cleanup();
        if (!cancelled) {
          setLoading(false);
          setError("Could not preview this 3D model. Embedded .glb or self-contained .gltf works best.");
        }
      }
    })();

    return () => {
      cancelled = true;
      cleanup();
    };
  }, [path, bytes]);

  return (
    <div className="flex h-full min-h-0 flex-col bg-w-term-bg text-w-term-text select-none">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-w-term-line bg-w-term-bar px-3 py-1.5 text-w-xs text-w-term-dim">
        <div className="flex items-center gap-2">
          <Cube size={14} className="text-w-term-cursor" />
          <span className="tabular-nums text-w-term-text">{stats ? `${stats.meshes} mesh${stats.meshes === 1 ? "" : "es"}, ${stats.triangles.toLocaleString()} tris` : "3D Model"}</span>
          <span>{formatBytes(size)}</span>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <button type="button" onClick={() => resetRef.current?.()} className="flex items-center gap-1 rounded-md border border-w-term-line px-2 py-0.5 hover:bg-w-term-raise hover:text-w-term-text">
            <ArrowsOutSimple size={12} />
            Reset
          </button>
          <button type="button" aria-pressed={grid} onClick={() => setGrid((v) => !v)} className={cn("flex items-center gap-1 rounded-md border border-w-term-line px-2 py-0.5", grid ? "bg-w-term-line text-w-term-text" : "hover:bg-w-term-raise")}>
            <GridFour size={12} />
            Grid
          </button>
          <button type="button" aria-pressed={wireframe} onClick={() => setWireframe((v) => !v)} className={cn("flex items-center gap-1 rounded-md border border-w-term-line px-2 py-0.5", wireframe ? "bg-w-term-line text-w-term-text" : "hover:bg-w-term-raise")}>
            <Polygon size={12} />
            Wireframe
          </button>
          <button type="button" aria-pressed={spin} onClick={() => setSpin((v) => !v)} className={cn("flex items-center gap-1 rounded-md border border-w-term-line px-2 py-0.5", spin ? "bg-w-term-line text-w-term-text" : "hover:bg-w-term-raise")}>
            <ArrowsClockwise size={12} />
            Spin
          </button>
          <button type="button" onClick={() => setBackdrop((b) => (b === "studio" ? "paper" : "studio"))} className="flex items-center gap-1 rounded-md border border-w-term-line px-2 py-0.5 hover:bg-w-term-raise hover:text-w-term-text">
            <SunDim size={12} />
            {backdrop === "studio" ? "Dark" : "Light"}
          </button>
        </div>
      </div>
      <div className="relative min-h-0 flex-1">
        <div ref={hostRef} className="h-full w-full" />
        {(loading || error) && (
          <div className="absolute inset-0 grid place-items-center bg-w-term-bg px-6 text-center text-w-sm text-w-term-dim">
            {error ?? <Shimmer>Loading 3D scene</Shimmer>}
          </div>
        )}
      </div>
    </div>
  );
}

export function WorkbenchMediaViewer({ path, size, data, text }: { path: string; size: number; data?: string | null; text?: string | null }) {
  const kind = fileMediaKind(path);
  const bytes = useMediaBytes(data, text);
  const url = useMediaObjectUrl(path, bytes);
  const actualSize = bytes ? bytes.byteLength : size;

  if (!kind || !bytes) {
    return (
      <div className="grid h-full place-items-center bg-w-term-bg px-6 text-center text-w-sm text-w-term-dim">
        Binary file ({formatBytes(size)}) cannot be displayed here.
      </div>
    );
  }

  if (kind === "model") return <ModelViewer path={path} bytes={bytes} size={actualSize} />;

  if (!url) {
    return (
      <div className="grid h-full place-items-center bg-w-term-bg text-w-sm text-w-term-dim">
        <Shimmer>Loading preview</Shimmer>
      </div>
    );
  }

  if (kind === "image") return <ImageViewer path={path} url={url} size={actualSize} empty={bytes.byteLength === 0} />;

  if (kind === "audio") {
    return (
      <div className="grid h-full place-items-center bg-w-term-bg p-6">
        <div className="flex w-full max-w-md flex-col gap-3 rounded-xl border border-w-term-line bg-w-term-bar p-5 text-w-term-text">
          <div className="flex items-center gap-2.5 text-w-sm font-semibold">
            <FileAudio size={18} className="text-w-term-cursor" />
            <span className="truncate">{path.split("/").pop() ?? path}</span>
            <span className="ml-auto tabular-nums text-w-xs font-normal text-w-term-dim">{formatBytes(size)}</span>
          </div>
          <audio controls src={url} className="w-full" />
        </div>
      </div>
    );
  }

  if (kind === "video") {
    const fileName = path.split("/").pop() ?? path;
    return (
      <div className="flex h-full min-h-0 flex-col bg-w-term-bg text-w-term-text">
        <div className="flex items-center gap-2 border-b border-w-term-line bg-w-term-bar px-3 py-1.5 text-w-xs text-w-term-dim">
          <FilmStrip size={14} className="text-w-term-cursor" />
          <span className="truncate text-w-term-text">{fileName}</span>
          <span className="ml-auto tabular-nums">{formatBytes(size)}</span>
        </div>
        <div className="grid min-h-0 w-full flex-1 place-items-center bg-w-term-bg p-4 @container-size">
          <VideoPlayer key={url} src={url} name={fileName} autoPlay={false} fit className="border-w-term-line shadow-[0_6px_28px_rgba(0,0,0,0.45)]" />
        </div>
      </div>
    );
  }

  return (
    <div className="flex h-full min-h-0 flex-col bg-w-term-bg text-w-term-text">
      <div className="flex items-center gap-2 border-b border-w-term-line bg-w-term-bar px-3 py-1.5 text-w-xs text-w-term-dim">
        <FilePdf size={14} className="text-w-term-cursor" />
        <span className="truncate text-w-term-text">{path.split("/").pop() ?? path}</span>
        <span className="ml-auto tabular-nums">{formatBytes(size)}</span>
      </div>
      <object data={url} type="application/pdf" className="min-h-0 w-full flex-1 bg-w-term-bg">
        <div className="grid h-full place-items-center px-6 text-center text-w-sm text-w-term-dim">
          <a href={url} download={path.split("/").pop() ?? "document.pdf"} className="rounded-lg border border-w-term-line bg-w-term-bar px-3 py-2 text-w-term-text hover:bg-w-term-raise">
            Download PDF ({formatBytes(size)})
          </a>
        </div>
      </object>
    </div>
  );
}
