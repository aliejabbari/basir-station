import { invoke } from "@tauri-apps/api/core";
import { Cable, RefreshCw } from "lucide-react";
import { useEffect, useState } from "react";
import { Button, Card } from "../components/primitives";
import type { FieldStrings } from "./strings";

type Role = "listen" | "poori" | "basir";
interface SerialStats {
  running: boolean;
  elapsed_ms: number;
  rx_bytes: number;
  poori_rx: number;
  basir_rx: number;
  tx: number;
  crc_errors: number;
  discarded: number;
  last_rx_ms: number | null;
  max_gap_ms: number;
  last_hex: string;
  last_time_sec: number | null;
  last_status: number | null;
  error: string | null;
}

const input = "max-w-full rounded-lg border border-line bg-panel px-2 py-1.5 text-[13px] text-main";

export function PooriSerial({ s, active }: { s: FieldStrings["pooriSerial"]; active: boolean }) {
  const [ports, setPorts] = useState<string[]>([]);
  const [port, setPort] = useState("");
  const [role, setRole] = useState<Role>("listen");
  const [stats, setStats] = useState<SerialStats | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const running = stats?.running ?? false;

  const refresh = async () => {
    try {
      const next = await invoke<string[]>("field_serial_ports");
      setPorts(next);
      setPort(current => next.includes(current) ? current : "");
      setError("");
    } catch (e) {
      setError(String(e));
    }
  };

  useEffect(() => {
    if (active && !running) void refresh();
  }, [active, running]);

  useEffect(() => {
    if (!running) return;
    let mounted = true;
    let timer: number;
    const poll = async () => {
      try {
        const next = await invoke<SerialStats>("field_serial_status");
        if (mounted) setStats(next);
      } catch (e) {
        if (mounted) setError(String(e));
      }
      if (mounted) timer = window.setTimeout(poll, 300);
    };
    timer = window.setTimeout(poll, 300);
    return () => { mounted = false; window.clearTimeout(timer); };
  }, [running]);

  const toggle = async () => {
    setBusy(true);
    setError("");
    try {
      if (running) setStats(await invoke<SerialStats>("field_serial_stop"));
      else {
        await invoke("field_serial_start", { port, role });
        setStats(await invoke<SerialStats>("field_serial_status"));
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Card title={s.title} icon={<Cable className="size-4" />}>
        <p className="mb-3 text-[13px] text-muted">{s.hint}</p>
        <div className="flex flex-wrap items-end gap-3">
          <label className="flex min-w-0 flex-col gap-1 text-[12px] text-muted">
            {s.port}
            <select className={input} dir="ltr" value={port} disabled={running || busy} onChange={e => setPort(e.target.value)}>
              <option value="">{ports.length ? s.pickPort : s.empty}</option>
              {ports.map(name => <option key={name}>{name}</option>)}
            </select>
          </label>
          <Button size="sm" variant="ghost" icon={<RefreshCw className="size-3.5" />} disabled={running || busy} onClick={() => void refresh()}>{s.refresh}</Button>
          <label className="flex flex-col gap-1 text-[12px] text-muted">
            {s.role}
            <select className={input} value={role} disabled={running || busy} onChange={e => setRole(e.target.value as Role)}>
              <option value="listen">{s.listen}</option><option value="poori">{s.poori}</option><option value="basir">{s.basir}</option>
            </select>
          </label>
          <Button size="sm" onClick={() => void toggle()} disabled={busy || (!port && !running)}>{running ? s.stop : s.start}</Button>
        </div>
        {stats && <>
          <dl className="mt-4 grid grid-cols-2 gap-3 sm:grid-cols-4">
            {[
              [s.tx, stats.tx], [s.bytes, stats.rx_bytes], [s.pooriRx, stats.poori_rx], [s.basirRx, stats.basir_rx],
              [s.crc, stats.crc_errors], [s.discarded, stats.discarded], [s.last, stats.last_rx_ms === null ? "—" : stats.elapsed_ms - stats.last_rx_ms], [s.gap, stats.max_gap_ms],
            ].map(([label, value]) => <div key={label}>
              <dt className="text-[12px] text-muted">{label}</dt><dd className="mono tabular-nums">{value}</dd>
            </div>)}
          </dl>
          {stats.last_hex && <div className="mt-3">
            <div className="text-[12px] text-muted">{s.packet} <bdi dir="ltr" className="mono">{stats.last_time_sec?.toFixed(3) ?? "—"} s{stats.last_status === null ? "" : ` · 0x${stats.last_status.toString(16).padStart(2, "0")}`}</bdi></div>
            <pre dir="ltr" className="mono mt-1 whitespace-pre-wrap break-words rounded-lg bg-panel px-2 py-1 text-[12px]">{stats.last_hex}</pre>
          </div>}
        </>}
        {(error || stats?.error) && <p role="alert" className="mt-2 text-[13px] text-crit">{error || stats?.error}</p>}
    </Card>
  );
}
