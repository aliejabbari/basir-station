// Illustrations of the new-board wizard: inline SVG drawn with the theme's colours (they follow light
// and dark), animated with CSS (styles.css, `wz-*`; still under prefers-reduced-motion). Labels inside
// the drawings come from the dictionary.

import clsx from "clsx";
import type { ReactNode } from "react";

import { useI18n } from "../../i18n";
import type { CarrierId } from "../../lib/types";

const C = {
  bg: "var(--c-bg)",
  card: "var(--c-card)",
  raised: "var(--c-raised)",
  line: "var(--c-line)",
  strong: "var(--c-line-strong)",
  fg: "var(--c-fg)",
  muted: "var(--c-muted)",
  dim: "var(--c-dim)",
  accent: "var(--c-accent)",
  accentSoft: "var(--c-accent-soft)",
  ok: "var(--c-ok)",
  okSoft: "var(--c-ok-soft)",
  warn: "var(--c-warn)",
  warnSoft: "var(--c-warn-soft)",
  crit: "var(--c-crit)",
};

export function Scene({ children, className, label }: { children: ReactNode; className?: string; label?: string }) {
  return (
    <svg viewBox="0 0 520 240" className={clsx("wz-art h-full w-full", className)} role="img" aria-label={label} direction="ltr">
      <defs>
        <pattern id="wz-dots" width="16" height="16" patternUnits="userSpaceOnUse">
          <circle cx="2" cy="2" r="1" fill={C.line} />
        </pattern>
        <linearGradient id="wz-glow" x1="0" x2="0" y1="0" y2="1">
          <stop offset="0" stopColor={C.accent} stopOpacity="0.28" />
          <stop offset="1" stopColor={C.accent} stopOpacity="0" />
        </linearGradient>
      </defs>
      <rect x="0" y="0" width="520" height="240" fill="url(#wz-dots)" opacity="0.7" />
      {children}
    </svg>
  );
}

function Label({ x, y, children, anchor = "middle", tone = C.dim, size = 9.5, weight = 500 }: { x: number; y: number; children: ReactNode; anchor?: "start" | "middle" | "end"; tone?: string; size?: number; weight?: number }) {
  return (
    <text x={x} y={y} textAnchor={anchor} fontSize={size} fontWeight={weight} fill={tone} fontFamily="var(--font-mono)">
      {children}
    </text>
  );
}

function Tick({ x, y, r = 14, tone = C.ok }: { x: number; y: number; r?: number; tone?: string }) {
  return (
    <g className="wz-pop" style={{ transformOrigin: `${x}px ${y}px`, transformBox: "view-box" }}>
      <circle cx={x} cy={y} r={r} fill={tone} />
      <path d={`M${x - r * 0.45} ${y} l${r * 0.32} ${r * 0.34} l${r * 0.6} -${r * 0.66}`} fill="none" stroke={C.card} strokeWidth={r * 0.22} strokeLinecap="round" strokeLinejoin="round" className="wz-draw" />
    </g>
  );
}

/** A laptop: this computer. `screen` draws on its display. */
function Laptop({ x, y, screen }: { x: number; y: number; screen?: ReactNode }) {
  return (
    <g transform={`translate(${x} ${y})`}>
      <rect x="6" y="0" width="108" height="70" rx="6" fill={C.card} stroke={C.strong} strokeWidth="2" />
      <rect x="13" y="7" width="94" height="56" rx="3" fill={C.bg} />
      <path d="M0 74 h120 l-8 10 h-104 z" fill={C.raised} stroke={C.strong} strokeWidth="2" strokeLinejoin="round" />
      <g transform="translate(13 7)">{screen}</g>
    </g>
  );
}

// ─────────────────────────── the carriers ───────────────────────────

/** Where things are on each carrier drawing (board coordinates, 220 x 140). */
export const LAYOUT: Record<CarrierId, { usb: [number, number]; dc: [number, number]; header: [number, number]; cols: number; jumperCol: number; led: [number, number] }> = {
  seeed_a603: { usb: [0, 44], dc: [220, 104], header: [148, 10], cols: 7, jumperCol: 1, led: [196, 80] },
  orin_nano_devkit: { usb: [0, 50], dc: [220, 110], header: [20, 112], cols: 6, jumperCol: 4, led: [200, 18] },
  recomputer_j401: { usb: [0, 52], dc: [220, 106], header: [26, 112], cols: 6, jumperCol: 4, led: [198, 20] },
};

function Header({ x, y, cols, hot, label }: { x: number; y: number; cols: number; hot?: number; label: string }) {
  const pins = [];
  for (let c = 0; c < cols; c++) {
    for (let r = 0; r < 2; r++) {
      const isHot = hot === c;
      pins.push(<rect key={`${c}${r}`} x={x + c * 9} y={y + r * 9} width="6" height="6" rx="1" fill={isHot ? C.warn : C.muted} />);
    }
  }
  return (
    <g>
      <rect x={x - 3} y={y - 3} width={cols * 9 + 3} height="21" rx="2" fill={C.bg} stroke={C.strong} />
      {pins}
      {hot != null && <circle cx={x + hot * 9 + 3} cy={y + 7.5} r="9" fill="none" stroke={C.warn} strokeWidth="1.5" className="wz-ring" />}
      <Label x={x + (cols * 9) / 2} y={y - 6} size={7.5}>
        {label}
      </Label>
    </g>
  );
}

function Fan({ cx, cy, r, spin }: { cx: number; cy: number; r: number; spin?: boolean }) {
  return (
    <g>
      <circle cx={cx} cy={cy} r={r} fill={C.bg} stroke={C.strong} strokeWidth="2" />
      <g className={spin ? "wz-spin" : undefined}>
        {[0, 72, 144, 216, 288].map((a) => (
          <path key={a} d={`M${cx} ${cy} q ${r * 0.55} -${r * 0.25} ${r * 0.8} ${r * 0.25}`} fill={C.raised} stroke={C.muted} strokeWidth="1" transform={`rotate(${a} ${cx} ${cy})`} />
        ))}
      </g>
      <circle cx={cx} cy={cy} r={r * 0.18} fill={C.muted} />
    </g>
  );
}

/** One carrier board with its module, drawn at (x, y). `on` lights it; `hot` marks the recovery pins. */
export function CarrierBoard({ carrier, x = 0, y = 0, on = true, hot = false, scale = 1 }: { carrier: CarrierId; x?: number; y?: number; on?: boolean; hot?: boolean; scale?: number }) {
  const { t } = useI18n();
  const L = LAYOUT[carrier];
  const a = t.wizard.art;
  const ledOn = on;
  if (carrier === "recomputer_j401") {
    return (
      <g transform={`translate(${x} ${y}) scale(${scale})`} style={{ opacity: on ? 1 : 0.72 }}>
        <rect x="0" y="0" width="220" height="140" rx="16" fill={C.raised} stroke={C.strong} strokeWidth="2" />
        <rect x="10" y="10" width="200" height="120" rx="10" fill="none" stroke={C.line} strokeDasharray="3 4" />
        {[0, 1, 2, 3, 4, 5, 6, 7].map((i) => (
          <rect key={i} x={50 + i * 15} y="22" width="8" height="58" rx="2" fill={C.line} />
        ))}
        <rect x="16" y="92" width="26" height="16" rx="2" fill={C.bg} stroke={C.strong} />
        <rect x="50" y="94" width="16" height="12" rx="2" fill={C.bg} stroke={C.strong} />
        <rect x="70" y="94" width="16" height="12" rx="2" fill={C.bg} stroke={C.strong} />
        <rect x="94" y="96" width="20" height="9" rx="2" fill={C.bg} stroke={C.strong} />
        <rect x={L.usb[0] - 2} y={L.usb[1] - 6} width="12" height="12" rx="3" fill={C.bg} stroke={C.accent} strokeWidth="1.5" />
        <circle cx={L.dc[0] - 6} cy={L.dc[1]} r="7" fill={C.bg} stroke={C.strong} strokeWidth="2" />
        <Header x={L.header[0]} y={L.header[1]} cols={L.cols} hot={hot ? L.jumperCol : undefined} label={a.recHeader} />
        <circle cx={L.led[0]} cy={L.led[1]} r="4" fill={ledOn ? C.ok : C.line} className={ledOn ? "wz-blink" : undefined} />
        <Label x={110} y={70} size={11} tone={C.muted} weight={700}>
          reComputer J401
        </Label>
      </g>
    );
  }
  const devkit = carrier === "orin_nano_devkit";
  return (
    <g transform={`translate(${x} ${y}) scale(${scale})`} style={{ opacity: on ? 1 : 0.72 }}>
      <rect x="0" y="0" width="220" height="140" rx="8" fill={C.raised} stroke={C.strong} strokeWidth="2" />
      {[14, 206].flatMap((cx) => [14, 126].map((cy) => <circle key={`${cx}${cy}`} cx={cx} cy={cy} r="4" fill={C.bg} stroke={C.line} />))}
      {/* the module on its SO-DIMM connector */}
      <rect x="44" y="26" width="112" height="72" rx="4" fill={C.card} stroke={C.accent} strokeWidth="1.6" />
      {devkit ? (
        <Fan cx={100} cy={62} r={30} spin={on} />
      ) : (
        <g>
          {[0, 1, 2, 3, 4, 5, 6, 7, 8].map((i) => (
            <rect key={i} x={54 + i * 11} y="34" width="6" height="56" rx="1.5" fill={C.line} />
          ))}
          <Label x={100} y={66} size={8} tone={C.accent} weight={700}>
            {a.module}
          </Label>
        </g>
      )}
      {/* the NVMe SSD under the module */}
      <rect x="60" y="104" width="90" height="14" rx="2" fill={C.bg} stroke={C.strong} />
      <Label x={105} y={114} size={7.5}>
        NVMe
      </Label>
      {/* ports */}
      <rect x="168" y="110" width="30" height="22" rx="2" fill={C.bg} stroke={C.strong} />
      <rect x="168" y="40" width="22" height="12" rx="2" fill={C.bg} stroke={C.strong} />
      <rect x="168" y="56" width="22" height="12" rx="2" fill={C.bg} stroke={C.strong} />
      <rect x="12" y="20" width="22" height="7" rx="1" fill={C.bg} stroke={C.strong} />
      <Label x={23} y={36} size={6.5}>
        CSI
      </Label>
      <rect x={L.usb[0] - 3} y={L.usb[1] - 6} width="12" height="12" rx="3" fill={C.bg} stroke={C.accent} strokeWidth="1.5" />
      <Label x={L.usb[0] + 16} y={L.usb[1] + 18} size={7} anchor="start">
        {devkit ? "USB-C" : "Micro-USB"}
      </Label>
      <rect x={L.dc[0] - 14} y={L.dc[1] - 7} width="14" height="14" rx="3" fill={C.bg} stroke={C.strong} strokeWidth="1.5" />
      <circle cx={L.dc[0] - 7} cy={L.dc[1]} r="3" fill={C.muted} />
      <Label x={L.dc[0] - 22} y={L.dc[1] + 3} size={7} anchor="end">
        DC
      </Label>
      <Header x={L.header[0]} y={L.header[1]} cols={L.cols} hot={hot ? L.jumperCol : undefined} label={devkit ? a.recButtons : a.recHeader14} />
      <circle cx={L.led[0]} cy={L.led[1]} r="4" fill={ledOn ? C.ok : C.line} className={ledOn ? "wz-blink" : undefined} />
    </g>
  );
}

/** The carrier as a picture for choosing it. */
export function CarrierPicture({ carrier, selected }: { carrier: CarrierId; selected?: boolean }) {
  return (
    <svg viewBox="-10 -10 240 160" className="wz-art h-full w-full" aria-hidden direction="ltr">
      <g className={selected ? "wz-bob" : undefined}>
        <CarrierBoard carrier={carrier} on={!!selected} />
      </g>
    </svg>
  );
}

// ─────────────────────────── recovery mode ───────────────────────────

/** 0 power off, 1 USB cable to this computer, 2 jumper on the recovery pins, 3 power on, 4 detected. */
export function RecoveryArt({ carrier, phase, detected, usbId }: { carrier: CarrierId; phase: number; detected: boolean; usbId?: string }) {
  const { t } = useI18n();
  const L = LAYOUT[carrier];
  const bx = 250;
  const by = 50;
  const usb: [number, number] = [bx + L.usb[0], by + L.usb[1]];
  const dc: [number, number] = [bx + L.dc[0], by + L.dc[1]];
  const hx = bx + L.header[0] + L.jumperCol * 9;
  const hy = by + L.header[1];
  const p = detected ? 4 : phase;
  return (
    <Scene label={t.wizard.steps.recovery.t}>
      <Laptop
        x={20}
        y={70}
        screen={
          p >= 4 ? (
            <g>
              <Tick x={47} y={22} r={12} />
              <Label x={47} y={48} size={8} tone={C.ok}>
                {usbId ?? ""}
              </Label>
            </g>
          ) : (
            <g>
              <rect x="10" y="12" width="74" height="4" rx="2" fill={C.line} />
              <rect x="10" y="22" width="52" height="4" rx="2" fill={C.line} />
              <rect x="10" y="32" width="64" height="4" rx="2" fill={C.line} className={p >= 1 ? "wz-blink" : undefined} />
            </g>
          )
        }
      />
      {/* USB cable: drawn when phase >= 1 */}
      <path d={`M140 150 C 190 150, 200 ${usb[1]}, ${usb[0] - 2} ${usb[1]}`} fill="none" stroke={C.accent} strokeWidth="3.5" strokeLinecap="round" pathLength={1} strokeDasharray="1" style={{ strokeDashoffset: p >= 1 ? 0 : 1 }} />
      {p >= 4 && <path d={`M140 150 C 190 150, 200 ${usb[1]}, ${usb[0] - 2} ${usb[1]}`} fill="none" stroke={C.card} strokeWidth="2" className="wz-flow" />}
      <CarrierBoard carrier={carrier} x={bx} y={by} on={p >= 3} hot={p === 2 || p === 3} />
      {/* the jumper: comes down onto the pins in phase 2 */}
      <g style={{ transform: `translateY(${p >= 2 ? 0 : -46}px)`, opacity: p >= 2 ? 1 : 0 }}>
        <rect x={hx - 2.5} y={hy - 3} width="11" height="21" rx="2.5" fill={C.warn} stroke={C.card} strokeWidth="1" />
        <rect x={hx} y={hy + 6} width="6" height="3" fill={C.card} opacity="0.5" />
      </g>
      {/* the power plug: pushed into the DC jack in phase 3 */}
      <g style={{ transform: `translateX(${p >= 3 ? 0 : 34}px)`, opacity: p >= 3 ? 1 : 0.55 }}>
        <rect x={dc[0] + 2} y={dc[1] - 6} width="20" height="12" rx="3" fill={C.muted} />
        <path d={`M${dc[0] + 22} ${dc[1]} C ${dc[0] + 40} ${dc[1]}, ${dc[0] + 30} 228, 512 228`} fill="none" stroke={C.muted} strokeWidth="3" strokeLinecap="round" />
      </g>
      {p >= 3 && <circle cx={bx + L.led[0]} cy={by + L.led[1]} r="10" fill="none" stroke={C.ok} strokeWidth="1.5" className="wz-ring" />}
    </Scene>
  );
}

/** 0 jumper off, 1 power cycled, 2 booting, 3 answering on SSH. */
export function FirstBootArt({ carrier, phase, ready }: { carrier: CarrierId; phase: number; ready: boolean }) {
  const { t } = useI18n();
  const L = LAYOUT[carrier];
  const bx = 250;
  const by = 50;
  const hx = bx + L.header[0] + L.jumperCol * 9;
  const hy = by + L.header[1];
  const p = ready ? 3 : phase;
  return (
    <Scene label={t.wizard.steps.firstboot.t}>
      <Laptop
        x={20}
        y={70}
        screen={
          <g>
            <Label x={6} y={14} anchor="start" size={8} tone={C.muted}>
              $ ssh vns@…
            </Label>
            {p >= 3 ? <Tick x={47} y={36} r={11} /> : <rect x="8" y="22" width="6" height="9" fill={C.accent} className="wz-blink" />}
          </g>
        }
      />
      {/* network: waves between the board and this computer once it boots */}
      <path d="M140 140 H 245" stroke={C.strong} strokeWidth="3" strokeLinecap="round" />
      {p >= 2 && <path d="M140 140 H 245" stroke={C.accent} strokeWidth="2" className="wz-flow" />}
      <CarrierBoard carrier={carrier} x={bx} y={by} on={p >= 2} />
      {/* the jumper lifts off */}
      <g style={{ transform: `translateY(${p >= 0 ? -40 : 0}px)`, opacity: p >= 1 ? 0 : 0.85 }} className={p === 0 ? "wz-bob" : undefined}>
        <rect x={hx - 2.5} y={hy - 3} width="11" height="21" rx="2.5" fill={C.warn} />
      </g>
      {p >= 2 && (
        <g>
          {[0, 0.6, 1.2].map((d) => (
            <circle key={d} cx={bx + 110} cy={by + 70} r="70" fill="none" stroke={C.accent} strokeOpacity="0.5" className="wz-wave" style={{ animationDelay: `${d}s` }} />
          ))}
        </g>
      )}
      {p === 1 && (
        <g transform={`translate(${bx + L.dc[0] + 10} ${by + L.dc[1] - 26})`}>
          <path d="M0 0 a12 12 0 1 0 12 0" fill="none" stroke={C.warn} strokeWidth="2.5" strokeLinecap="round" className="wz-spin" />
        </g>
      )}
    </Scene>
  );
}

// ─────────────────────────── the kit and the flash ───────────────────────────

export function KitArt({ running, ready, fraction }: { running: boolean; ready: boolean; fraction: number }) {
  const { t } = useI18n();
  const boxes = ["BSP", "rootfs", "603_jp62"];
  return (
    <Scene label={t.wizard.steps.kit.t}>
      {boxes.map((b, i) => (
        <g key={b} className={running ? "wz-drop" : undefined} style={{ animationDelay: `${i * 0.6}s` }}>
          <rect x={60 + i * 74} y={36} width="60" height="44" rx="6" fill={C.card} stroke={C.strong} strokeWidth="2" />
          <path d={`M${60 + i * 74} 50 h60`} stroke={C.line} strokeWidth="2" />
          <rect x={84 + i * 74} y={46} width="12" height="8" rx="2" fill={C.accent} opacity="0.8" />
          <Label x={90 + i * 74} y={72} size={8.5}>
            {b}
          </Label>
        </g>
      ))}
      {/* the folder */}
      <path d="M70 120 h70 l12 12 h160 a8 8 0 0 1 8 8 v66 a8 8 0 0 1 -8 8 h-234 a8 8 0 0 1 -8 -8 v-78 a8 8 0 0 1 8 -8z" fill={C.raised} stroke={ready ? C.ok : C.accent} strokeWidth="2" />
      <rect x="78" y="190" width="230" height="8" rx="4" fill={C.bg} />
      <rect x="78" y="190" width={230 * Math.min(1, Math.max(ready ? 1 : fraction, 0))} height="8" rx="4" fill={ready ? C.ok : C.accent} />
      <Label x={194} y={170} size={12} tone={C.fg} weight={700}>
        Linux_for_Tegra
      </Label>
      {/* the gear on the right */}
      <g transform="translate(400 120)">
        <g className={running ? "wz-spin" : undefined}>
          {[0, 45, 90, 135, 180, 225, 270, 315].map((a) => (
            <rect key={a} x="-6" y="-46" width="12" height="16" rx="2" fill={C.muted} transform={`rotate(${a})`} />
          ))}
          <circle r="34" fill={C.muted} />
          <circle r="14" fill={C.raised} />
        </g>
        {ready && <Tick x={0} y={0} r={20} />}
      </g>
    </Scene>
  );
}

export function FlashArt({ carrier, fraction, running, done, failed }: { carrier: CarrierId; fraction: number; running: boolean; done: boolean; failed: boolean }) {
  const { t } = useI18n();
  const f = Math.max(0, Math.min(1, fraction));
  return (
    <Scene label={t.wizard.steps.flash.t}>
      <Laptop
        x={20}
        y={70}
        screen={
          <g>
            <circle cx="47" cy="27" r="18" fill="none" stroke={C.line} strokeWidth="5" />
            <circle cx="47" cy="27" r="18" fill="none" stroke={failed ? C.crit : done ? C.ok : C.accent} strokeWidth="5" pathLength={1} strokeDasharray="1" transform="rotate(-90 47 27)" style={{ strokeDashoffset: 1 - f }} />
            <Label x={47} y={31} size={10} tone={C.fg} weight={700}>
              {`${Math.round(f * 100)}%`}
            </Label>
          </g>
        }
      />
      <path d="M140 150 C 190 150, 200 94, 248 94" fill="none" stroke={C.accent} strokeWidth="3.5" strokeLinecap="round" />
      {running && <path d="M140 150 C 190 150, 200 94, 248 94" fill="none" stroke={C.card} strokeWidth="2" className="wz-flow" />}
      <CarrierBoard carrier={carrier} x={250} y={50} on={running || done} />
      {/* the NVMe filling */}
      <rect x={250 + 61} y={50 + 105} width={88 * f} height="12" rx="1.5" fill={failed ? C.crit : done ? C.ok : C.accent} opacity="0.75" />
      {done && <Tick x={470} y={40} r={16} />}
    </Scene>
  );
}

export function IdentityArt({ hostname, ip, user }: { hostname: string; ip: string; user: string }) {
  const { t } = useI18n();
  return (
    <Scene label={t.wizard.steps.identity.t}>
      <g className="wz-bob">
        <rect x="150" y="40" width="220" height="150" rx="14" fill={C.card} stroke={C.accent} strokeWidth="2" />
        <rect x="150" y="40" width="220" height="34" rx="14" fill={C.accentSoft} />
        <circle cx="190" cy="118" r="24" fill={C.raised} stroke={C.strong} strokeWidth="2" />
        <path d="M178 112 a12 12 0 0 1 24 0 v10 h-24 z" fill={C.muted} />
        <rect x="186" y="104" width="8" height="10" rx="2" fill={C.card} />
        <Label x={232} y={62} anchor="start" size={12} tone={C.accent} weight={700}>
          {hostname || "—"}
        </Label>
        <Label x={232} y={110} anchor="start" size={11} tone={C.fg}>
          {user || "—"}
        </Label>
        <Label x={232} y={130} anchor="start" size={11} tone={C.fg}>
          {ip || "—"}
        </Label>
        <rect x="232" y="146" width="110" height="6" rx="3" fill={C.line} />
        <rect x="232" y="160" width="80" height="6" rx="3" fill={C.line} />
      </g>
      {[0, 0.7].map((d) => (
        <circle key={d} cx="430" cy="115" r="30" fill="none" stroke={C.accent} strokeOpacity="0.6" className="wz-wave" style={{ animationDelay: `${d}s` }} />
      ))}
      <circle cx="430" cy="115" r="6" fill={C.accent} />
      <path d="M370 115 H 424" stroke={C.accent} strokeWidth="2" strokeDasharray="4 4" />
    </Scene>
  );
}

// ─────────────────────────── preparing BASIR ───────────────────────────

export function CameraDriverArt({ state }: { state: "idle" | "rebooting" | "ok" }) {
  const { t } = useI18n();
  return (
    <Scene label={t.wizard.steps.camera_driver.t}>
      {/* the IMX296 camera */}
      <g transform="translate(70 60)">
        <rect x="0" y="20" width="110" height="80" rx="10" fill={C.card} stroke={C.strong} strokeWidth="2" />
        <circle cx="55" cy="60" r="30" fill={C.raised} stroke={C.accent} strokeWidth="2.5" />
        <circle cx="55" cy="60" r="16" fill={C.bg} stroke={C.strong} />
        <circle cx="48" cy="53" r="5" fill={C.accent} opacity="0.5" />
        <Label x={55} y={116} size={9}>
          IMX296
        </Label>
      </g>
      {/* the driver going into the board */}
      <path d="M190 120 H 300" stroke={C.strong} strokeWidth="3" strokeLinecap="round" />
      {state !== "ok" && <path d="M190 120 H 300" stroke={C.accent} strokeWidth="2" className="wz-flow" />}
      <g transform="translate(250 96)" className={state === "idle" ? "wz-bob" : undefined}>
        <rect x="-26" y="-14" width="52" height="28" rx="5" fill={C.accentSoft} stroke={C.accent} />
        <Label x={0} y={4} size={9} tone={C.accent} weight={700}>
          .ko
        </Label>
      </g>
      <g transform="translate(310 60)">
        <rect x="0" y="0" width="140" height="120" rx="10" fill={C.raised} stroke={C.strong} strokeWidth="2" />
        <rect x="30" y="30" width="80" height="60" rx="4" fill={C.card} stroke={C.accent} strokeWidth="1.5" />
        {[0, 1, 2, 3, 4, 5].map((i) => (
          <rect key={i} x={38 + i * 12} y="38" width="5" height="44" rx="1" fill={C.line} />
        ))}
        <Label x={70} y={108} size={8.5}>
          /dev/video0
        </Label>
      </g>
      {state === "rebooting" && (
        <g transform="translate(470 50)">
          <g className="wz-spin">
            <path d="M-14 0 a14 14 0 1 1 4 10" fill="none" stroke={C.warn} strokeWidth="3" strokeLinecap="round" />
            <path d="M-14 0 l-4 -8 l9 1 z" fill={C.warn} />
          </g>
        </g>
      )}
      {state === "ok" && <Tick x={470} y={50} r={18} />}
    </Scene>
  );
}

export function SoftwareArt({ running, fraction, done }: { running: boolean; fraction: number; done: boolean }) {
  const { t } = useI18n();
  const layers = ["Basir_HIL", "LoMa", "runtime_libs"];
  return (
    <Scene label={t.wizard.steps.software.t}>
      <Laptop
        x={20}
        y={70}
        screen={
          <g>
            <rect x="22" y="10" width="50" height="36" rx="4" fill={C.raised} stroke={C.accent} />
            <Label x={47} y={33} size={8} tone={C.accent} weight={700}>
              .tar.zst
            </Label>
          </g>
        }
      />
      <path d="M140 150 C 200 150, 220 130, 300 130" fill="none" stroke={C.strong} strokeWidth="3" strokeLinecap="round" />
      {running && <path d="M140 150 C 200 150, 220 130, 300 130" fill="none" stroke={C.accent} strokeWidth="2" className="wz-flow" />}
      {running && (
        <g className="wz-slide" style={{ ["--wz-dx" as string]: "110px" }}>
          <rect x="168" y="118" width="22" height="18" rx="3" fill={C.accent} opacity="0.85" />
        </g>
      )}
      <g transform="translate(310 40)">
        <rect x="0" y="0" width="180" height="160" rx="12" fill={C.raised} stroke={C.strong} strokeWidth="2" />
        {layers.map((l, i) => {
          const shown = done || fraction > (2 - i) / 3 - 0.01 || !running ? (done ? 1 : running ? 1 : 0.35) : 0.15;
          return (
            <g key={l} style={{ opacity: shown }}>
              <rect x="20" y={22 + i * 42} width="140" height="32" rx="6" fill={C.card} stroke={i === 0 ? C.accent : C.strong} strokeWidth="1.5" />
              <Label x={90} y={42 + i * 42} size={10} tone={i === 0 ? C.accent : C.muted} weight={600}>
                {l}
              </Label>
            </g>
          );
        })}
      </g>
      {done && <Tick x={480} y={36} r={16} />}
    </Scene>
  );
}

export function ServicesArt({ ok }: { ok: boolean }) {
  const { t } = useI18n();
  const gear = (cx: number, cy: number, r: number, cls: string) => (
    <g transform={`translate(${cx} ${cy})`}>
      <g className={cls}>
        {[0, 40, 80, 120, 160, 200, 240, 280, 320].map((a) => (
          <rect key={a} x={-r * 0.18} y={-r - 8} width={r * 0.36} height="14" rx="2" fill={C.muted} transform={`rotate(${a})`} />
        ))}
        <circle r={r} fill={C.muted} />
        <circle r={r * 0.4} fill={C.raised} />
      </g>
    </g>
  );
  return (
    <Scene label={t.wizard.steps.services.t}>
      {gear(130, 110, 40, "wz-spin-slow")}
      {gear(205, 70, 26, "wz-spin-rev")}
      {gear(210, 160, 22, "wz-spin")}
      {/* the power gauge */}
      <g transform="translate(380 140)">
        <path d="M-80 0 A80 80 0 0 1 80 0" fill="none" stroke={C.line} strokeWidth="14" strokeLinecap="round" />
        <path d="M-80 0 A80 80 0 0 1 80 0" fill="none" stroke={ok ? C.ok : C.warn} strokeWidth="14" strokeLinecap="round" pathLength={1} strokeDasharray="1" style={{ strokeDashoffset: ok ? 0 : 0.45 }} />
        <g style={{ transform: `rotate(${ok ? 150 : 0}deg)`, transformOrigin: "0px 0px" }}>
          <path d="M0 0 L-4 -6 L0 -64 L4 -6 z" fill={C.fg} transform="rotate(-82)" />
        </g>
        <circle r="7" fill={C.fg} />
        <Label x={0} y={26} size={11} tone={ok ? C.ok : C.warn} weight={700}>
          MAXN_SUPER
        </Label>
      </g>
    </Scene>
  );
}

export function ConfigArt() {
  const { t } = useI18n();
  return (
    <Scene label={t.wizard.steps.config.t}>
      <rect x="110" y="30" width="300" height="180" rx="14" fill={C.card} stroke={C.strong} strokeWidth="2" />
      {[0, 1, 2, 3].map((i) => (
        <g key={i}>
          <rect x="140" y={60 + i * 38} width="240" height="6" rx="3" fill={C.line} />
          <g className="wz-slide" style={{ ["--wz-dx" as string]: `${[60, -50, 80, -30][i]}px`, animationDelay: `${i * 0.4}s` }}>
            <circle cx={[200, 300, 170, 330][i]} cy={63 + i * 38} r="10" fill={i === 0 ? C.accent : C.raised} stroke={C.accent} strokeWidth="2" />
          </g>
        </g>
      ))}
    </Scene>
  );
}

export function DemArt({ running, done }: { running: boolean; done: boolean }) {
  const { t } = useI18n();
  return (
    <Scene label={t.wizard.steps.dem.t}>
      <clipPath id="wz-dem-clip">
        <rect x="100" y="30" width="320" height="180" rx="12" />
      </clipPath>
      <g clipPath="url(#wz-dem-clip)">
        <rect x="100" y="30" width="320" height="180" fill={C.card} />
        {[0, 1, 2, 3, 4, 5].map((i) => (
          <path key={i} d={`M100 ${190 - i * 26} C 160 ${150 - i * 26}, 220 ${210 - i * 30}, 280 ${170 - i * 24} S 380 ${120 - i * 18}, 420 ${150 - i * 22}`} fill="none" stroke={done ? C.ok : C.accent} strokeOpacity={0.25 + i * 0.12} strokeWidth="2" />
        ))}
        {(running || !done) && (
          <g className="wz-scan">
            <rect x="100" y="30" width="20" height="180" fill="url(#wz-glow)" transform="rotate(90 110 120) translate(-90 0)" opacity="0.0" />
            <rect x="100" y="30" width="3" height="180" fill={C.accent} opacity="0.6" />
          </g>
        )}
      </g>
      <rect x="100" y="30" width="320" height="180" rx="12" fill="none" stroke={C.strong} strokeWidth="2" />
      {done && <Tick x={450} y={50} r={16} />}
    </Scene>
  );
}

export function MapsArt({ done }: { done: boolean }) {
  const { t } = useI18n();
  const cells = [];
  for (let r = 0; r < 5; r++) {
    for (let c = 0; c < 9; c++) {
      cells.push(<rect key={`${r}${c}`} x={100 + c * 36} y={30 + r * 36} width="33" height="33" rx="3" fill={(r + c) % 3 === 0 ? C.accent : C.raised} fillOpacity={(r + c) % 3 === 0 ? 0.35 : 1} stroke={C.line} className={done ? undefined : "wz-tile"} style={{ animationDelay: `${(r * 9 + c) * 0.06}s` }} />);
    }
  }
  return (
    <Scene label={t.wizard.steps.maps.t}>
      {cells}
      <path d="M118 190 C 180 140, 230 160, 270 110 S 360 60, 410 70" fill="none" stroke={C.warn} strokeWidth="3" strokeDasharray="7 6" />
      {done && <Tick x={460} y={50} r={16} />}
    </Scene>
  );
}

export function CameraArt({ done }: { done: boolean }) {
  const { t } = useI18n();
  const squares = [];
  for (let r = 0; r < 5; r++) for (let c = 0; c < 7; c++) if ((r + c) % 2 === 0) squares.push(<rect key={`${r}${c}`} x={300 + c * 22} y={50 + r * 22} width="22" height="22" fill={C.fg} opacity="0.85" />);
  return (
    <Scene label={t.wizard.steps.camera.t}>
      <rect x="296" y="46" width="162" height="118" fill={C.card} stroke={C.strong} strokeWidth="2" />
      <g className={done ? undefined : "wz-focus"}>{squares}</g>
      <g transform="translate(150 110)">
        <circle r="62" fill={C.raised} stroke={C.strong} strokeWidth="3" />
        <circle r="44" fill={C.card} stroke={C.accent} strokeWidth="3" className={done ? undefined : "wz-spin-slow"} strokeDasharray="10 6" />
        <circle r="24" fill={C.bg} />
        <circle cx="-8" cy="-8" r="6" fill={C.accent} opacity="0.4" />
      </g>
      <path d="M212 110 H 290" stroke={C.accent} strokeWidth="2" strokeDasharray="4 5" />
      {done && <Tick x={470} y={40} r={16} />}
    </Scene>
  );
}

export function SummaryArt({ done, total }: { done: number; total: number }) {
  const { t } = useI18n();
  const rows = Math.min(total, 10);
  return (
    <Scene label={t.wizard.steps.summary.t}>
      <rect x="150" y="16" width="220" height="208" rx="14" fill={C.card} stroke={C.strong} strokeWidth="2" />
      {Array.from({ length: rows }).map((_, i) => {
        const ok = i < done;
        return (
          <g key={i}>
            <circle cx="178" cy={36 + i * 19.5} r="6.5" fill={ok ? C.ok : C.line} />
            {ok && <path d={`M174.5 ${36 + i * 19.5} l2.6 2.6 l4.6 -5`} fill="none" stroke={C.card} strokeWidth="1.8" strokeLinecap="round" className="wz-draw" style={{ animationDelay: `${i * 0.12}s` }} />}
            <rect x="194" y={33 + i * 19.5} width={[140, 110, 150, 96, 130, 120, 100, 140, 116, 90][i]} height="6" rx="3" fill={ok ? C.okSoft : C.line} />
          </g>
        );
      })}
    </Scene>
  );
}
