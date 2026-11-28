import { useEffect, useId, useRef } from "react";
import flowCoordinates from "./brand/liquid-flow.png";
import restTexture from "./brand/liquid-rest.png";
import { motionDisabled } from "./motion/visual";
import "./liquid-fill.css";

const WIDTH = 1278;
const HEIGHT = 270;
const DISPLACEMENT_SCALE = 1340;

/** Moves the original pigment through one reversible, SVG-sampled color field. */
export function LiquidFill({ interactive = true }: { interactive?: boolean }) {
  const id = useId();
  const svg = useRef<SVGSVGElement>(null);
  const texture = useRef<SVGImageElement>(null);
  const displacement = useRef<SVGFEDisplacementMapElement>(null);
  const warp = `${id}-liquid-warp`;

  useEffect(() => {
    if (!interactive) return;
    const control = svg.current?.closest<HTMLElement>("[data-liquid-control]");
    const image = texture.current;
    const flow = displacement.current;
    if (!control || !image || !flow) return;

    let progress = 0;
    let target = 0;
    let frame = 0;
    let pointerInside =
      matchMedia("(any-hover: hover)").matches && control.matches(":hover");
    const reduce = matchMedia("(prefers-reduced-motion: reduce)");

    const paint = (position: number) => {
      progress = position;
      flow.setAttribute("scale", String(DISPLACEMENT_SCALE * position));
      if (position === 0) {
        image.removeAttribute("filter");
      } else if (!image.hasAttribute("filter")) {
        image.setAttribute("filter", `url(#${warp})`);
      }
    };

    const update = () => {
      const keyboard =
        control.matches(":focus-visible") ||
        control.querySelector(":focus-visible") !== null;
      const next =
        !control.matches(":disabled, [aria-disabled='true']") &&
        (pointerInside || keyboard)
          ? 1
          : 0;
      const immediate = reduce.matches || motionDisabled();
      if (next === target && !immediate) return;
      target = next;
      cancelAnimationFrame(frame);
      if (immediate || next === progress) {
        paint(next);
        return;
      }
      const configured = getComputedStyle(control)
        .getPropertyValue("--motion-base")
        .trim();
      const time = parseFloat(configured) * (configured.endsWith("ms") ? 1 : 1000);
      const start = progress;
      const duration = (Number.isFinite(time) ? time * 1.25 : 300) *
        Math.abs(next - start);
      const started = performance.now();
      const tick = (now: number) => {
        if (motionDisabled()) {
          paint(next);
          return;
        }
        const elapsed = Math.min(1, (now - started) / Math.max(1, duration));
        const eased = elapsed * elapsed * (3 - 2 * elapsed);
        paint(elapsed === 1 ? next : start + (next - start) * eased);
        if (elapsed < 1) frame = requestAnimationFrame(tick);
      };
      frame = requestAnimationFrame(tick);
    };
    const enter = (event: PointerEvent) => {
      if (event.pointerType === "touch") return;
      pointerInside = true;
      update();
    };
    const leave = () => {
      pointerInside = false;
      update();
    };
    // Focusout fires before the browser has resolved the next focus-visible element.
    const focus = () => {
      queueMicrotask(() => {
        if (active) update();
      });
    };
    let active = true;
    control.addEventListener("pointerenter", enter);
    control.addEventListener("pointerleave", leave);
    control.addEventListener("focusin", focus);
    control.addEventListener("focusout", focus);
    reduce.addEventListener("change", update);
    update();
    return () => {
      active = false;
      cancelAnimationFrame(frame);
      control.removeEventListener("pointerenter", enter);
      control.removeEventListener("pointerleave", leave);
      control.removeEventListener("focusin", focus);
      control.removeEventListener("focusout", focus);
      reduce.removeEventListener("change", update);
      paint(0);
    };
  }, [interactive, warp]);

  return (
    <span className="liquid-fill" aria-hidden="true">
      <svg
        ref={svg}
        viewBox={`0 0 ${WIDTH} ${HEIGHT}`}
        preserveAspectRatio="none"
        focusable="false"
      >
        {interactive && (
          <defs>
            <filter
              id={warp}
              x="0"
              y="0"
              width={WIDTH}
              height={HEIGHT}
              filterUnits="userSpaceOnUse"
              colorInterpolationFilters="sRGB"
            >
              {/* The red and green channels encode horizontal and vertical sample offsets. */}
              <feImage
                href={flowCoordinates}
                width={WIDTH}
                height={HEIGHT}
                preserveAspectRatio="none"
                result="coordinates"
              />
              <feDisplacementMap
                ref={displacement}
                in="SourceGraphic"
                in2="coordinates"
                scale="0"
                xChannelSelector="R"
                yChannelSelector="G"
              />
            </filter>
          </defs>
        )}
        <image
          ref={texture}
          href={restTexture}
          width={WIDTH}
          height={HEIGHT}
          preserveAspectRatio="none"
        />
      </svg>
    </span>
  );
}
