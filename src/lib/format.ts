// Numbers, sizes, durations and dates in the UI language. Technical strings (paths, IPs,
// hashes, versions) are never localized: they are shown LTR with Latin digits.

export type Lang = "fa" | "en";

export interface Fmt {
  lang: Lang;
  num(n: number | null | undefined, maxFrac?: number): string;
  int(n: number | null | undefined): string;
  pct(n: number | null | undefined, maxFrac?: number): string;
  bytes(n: number | null | undefined): string;
  duration(s: number | null | undefined): string;
  ago(unix: number | null | undefined, now?: number): string;
  date(unix: number | null | undefined, withTime?: boolean): string;
  temp(c: number | null | undefined): string;
  skew(s: number | null | undefined): string;
  digits(s: string): string;
  /** h:mm:ss (or m:ss) of a count of seconds: a point inside a recording. */
  hms(s: number | null | undefined): string;
  /** A whole number of minutes, "22 min" / «۲۲ دقیقه». */
  minutes(s: number | null | undefined): string;
}

const FA_DIGITS = "۰۱۲۳۴۵۶۷۸۹";

export function makeFmt(lang: Lang, persianDigits = true): Fmt {
  const fa = lang === "fa";
  const locale = fa && persianDigits ? "fa-IR" : "en-US";
  const nf = (maxFrac: number) => new Intl.NumberFormat(locale, { maximumFractionDigits: maxFrac });
  const cache = new Map<number, Intl.NumberFormat>();
  const fmtN = (n: number, maxFrac: number) => {
    let f = cache.get(maxFrac);
    if (!f) {
      f = nf(maxFrac);
      cache.set(maxFrac, f);
    }
    return f.format(n);
  };
  const dash = "—";
  const self: Fmt = {
    lang,
    num: (n, maxFrac = 1) => (n == null || !Number.isFinite(n) ? dash : fmtN(n, maxFrac)),
    int: (n) => (n == null || !Number.isFinite(n) ? dash : fmtN(Math.round(n), 0)),
    pct: (n, maxFrac = 0) => (n == null || !Number.isFinite(n) ? dash : fa ? `${fmtN(n, maxFrac)}٪` : `${fmtN(n, maxFrac)}%`),
    bytes: (n) => {
      if (n == null || !Number.isFinite(n)) return dash;
      const units = fa ? ["بایت", "کیلوبایت", "مگابایت", "گیگابایت", "ترابایت"] : ["B", "KB", "MB", "GB", "TB"];
      let v = n;
      let i = 0;
      while (v >= 1024 && i < units.length - 1) {
        v /= 1024;
        i++;
      }
      return `${fmtN(v, v >= 100 || i === 0 ? 0 : 1)} ${units[i]}`;
    },
    duration: (s) => {
      if (s == null || !Number.isFinite(s)) return dash;
      const neg = s < 0;
      let x = Math.abs(s);
      const d = Math.floor(x / 86400);
      x -= d * 86400;
      const h = Math.floor(x / 3600);
      x -= h * 3600;
      const m = Math.floor(x / 60);
      const sec = Math.floor(x - m * 60);
      const parts: string[] = [];
      const u = fa
        ? { d: "روز", h: "ساعت", m: "دقیقه", s: "ثانیه", and: " و " }
        : { d: "d", h: "h", m: "min", s: "s", and: " " };
      if (d) parts.push(`${fmtN(d, 0)} ${u.d}`);
      if (h && parts.length < 2) parts.push(`${fmtN(h, 0)} ${u.h}`);
      if (m && parts.length < 2 && !d) parts.push(`${fmtN(m, 0)} ${u.m}`);
      if (!d && !h && (sec || parts.length === 0) && parts.length < 2) parts.push(`${fmtN(sec, 0)} ${u.s}`);
      const out = parts.join(u.and);
      return neg && !fa ? `−${out}` : out;
    },
    ago: (unix, now = Date.now() / 1000) => {
      if (unix == null) return dash;
      const s = Math.max(0, now - unix);
      if (s < 5) return fa ? "همین حالا" : "just now";
      return fa ? `${self.duration(s)} پیش` : `${self.duration(s)} ago`;
    },
    date: (unix, withTime = true) => {
      if (unix == null || !Number.isFinite(unix)) return dash;
      const d = new Date(unix * 1000);
      const opts: Intl.DateTimeFormatOptions = withTime
        ? { year: "numeric", month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" }
        : { year: "numeric", month: "short", day: "numeric" };
      const loc = fa ? (persianDigits ? "fa-IR-u-ca-persian" : "fa-IR-u-ca-persian-nu-latn") : "en-GB";
      return new Intl.DateTimeFormat(loc, opts).format(d);
    },
    temp: (c) => (c == null || !Number.isFinite(c) ? dash : `${fmtN(c, 1)}°`),
    skew: (s) => {
      if (s == null || !Number.isFinite(s)) return dash;
      const d = self.duration(Math.abs(s));
      return fa ? `${d} ${s < 0 ? "عقب" : "جلو"}` : `${d} ${s < 0 ? "behind" : "ahead"}`;
    },
    digits: (s) => (fa && persianDigits ? s.replace(/[0-9]/g, (ch) => FA_DIGITS[Number(ch)]) : s),
    hms: (s) => {
      if (s == null || !Number.isFinite(s)) return dash;
      const x = Math.max(0, Math.round(s));
      const h = Math.floor(x / 3600);
      const m = Math.floor((x % 3600) / 60);
      const sec = x % 60;
      const two = (n: number) => self.digits(String(n).padStart(2, "0"));
      return h ? `${self.digits(String(h))}:${two(m)}:${two(sec)}` : `${self.digits(String(m))}:${two(sec)}`;
    },
    minutes: (s) => {
      if (s == null || !Number.isFinite(s)) return dash;
      const m = Math.round(s / 60);
      return fa ? `${fmtN(m, 0)} دقیقه` : `${fmtN(m, 0)} min`;
    },
  };
  return self;
}

/** Fill `{name}` placeholders. */
export function fill(template: string, params: Record<string, string | number | null | undefined>): string {
  return template.replace(/\{(\w+)\}/g, (_, k: string) => {
    const v = params[k];
    return v == null ? "—" : String(v);
  });
}

export function shortHash(h: string | null | undefined, n = 8): string {
  return h ? h.slice(0, n) : "—";
}

export function baseName(p: string | null | undefined): string {
  if (!p) return "—";
  const parts = p.split("/");
  return parts[parts.length - 1] || p;
}

/** The date in the Persian calendar with Latin digits, `1405-07-28`: what a config or a folder is named. */
export function jalaliDate(unix: number = Date.now() / 1000): string {
  const parts = new Intl.DateTimeFormat("fa-IR-u-ca-persian-nu-latn", { year: "numeric", month: "2-digit", day: "2-digit" }).formatToParts(new Date(unix * 1000));
  const get = (t: string) => parts.find((p) => p.type === t)?.value ?? "";
  return `${get("year")}-${get("month")}-${get("day")}`;
}
