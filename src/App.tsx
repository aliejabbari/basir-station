import { lazy, Suspense, useEffect, useRef } from "react";

import { BoardDialogs, BoardsHome, emptyProfile } from "./components/Boards";
import { DownloadsDock } from "./components/Downloads";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { PlanDialog } from "./components/PlanDialog";
import { NetworkBanner, PowerBanner, Sidebar, Toasts, TopBar } from "./components/Shell";
import { Wizard, WizardResumeChip } from "./components/wizard/Wizard";
import { useI18n } from "./i18n";
import { api } from "./lib/api";
import { useStore } from "./lib/store";
import RecordingsPage from "./pages/Recordings";
import SoftwarePage from "./pages/Software";
import StatusPage from "./pages/Status";
// the map libraries load only when a page with a map is opened
const LivePage = lazy(() => import("./pages/Live"));
const MapPage = lazy(() => import("./pages/Map"));
const CameraPage = lazy(() => import("./pages/Camera"));

function useDocumentSettings() {
  const { lang, dir } = useI18n();
  const theme = useStore((s) => s.theme);
  useEffect(() => {
    document.documentElement.lang = lang;
    document.documentElement.dir = dir;
    document.title = lang === "fa" ? "بصیر استیشن" : "BASIR Station";
  }, [lang, dir]);
  useEffect(() => {
    const apply = () => {
      const dark = theme === "dark" || (theme === "system" && window.matchMedia("(prefers-color-scheme: dark)").matches);
      document.documentElement.dataset.theme = dark ? "dark" : "light";
    };
    apply();
    if (theme !== "system") return;
    const mq = window.matchMedia("(prefers-color-scheme: dark)");
    mq.addEventListener("change", apply);
    return () => mq.removeEventListener("change", apply);
  }, [theme]);
}

export default function App() {
  useDocumentSettings();
  const page = useStore((s) => s.page);
  const init = useStore((s) => s.init);
  const board = useStore((s) => (s.selected ? s.boards[s.selected] : null));
  const mainRef = useRef<HTMLElement>(null);
  useEffect(() => {
    mainRef.current?.scrollTo({ top: 0 });
  }, [page]);
  useEffect(() => {
    void init();
  }, [init]);
  const tour = useStore((s) => s.appInfo?.tour);
  useEffect(() => {
    if (!tour) return;
    // a scripted walk through the pages on the demo boards (BASIR_STATION_TOUR)
    let stop = false;
    const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
    const run = async () => {
      const st = () => useStore.getState();
      await wait(2500);
      const host = st().appInfo?.tour_host;
      if (host) {
        // a real board: saved by address with no password (the known ones are tried), then its map
        await st().loadProfiles();
        const known = st().profiles.find((v) => v.profile.host === host && !v.demo)?.profile;
        const saved = known ?? (await api.saveProfile(emptyProfile(host), null));
        await st().loadProfiles();
        await st().connect(saved.id);
        for (const [p, ms] of [["map", 70000], ["software", 12000], ["camera", 6000], ["status", 8000]] as [string, number][]) {
          if (stop) return;
          st().go(p as never);
          console.info(`tour:${p}`);
          await wait(ms);
        }
        return;
      }
      await st().connect("demo-vns");
      const steps: [string, number][] = [["status", 6000], ["recordings", 9000], ["map", 20000], ["camera", 6000], ["software", 6000], ["live", 20000]];
      for (const [p, ms] of steps) {
        if (stop) return;
        st().go(p as never);
        console.info(`tour:${p}`);
        await wait(ms);
      }
      await st().connect("demo-troubled");
      st().go("status");
      await wait(6000);
      st().setLang("en");
      await wait(4000);
      st().setTheme("light");
      await wait(4000);
      st().setLang("fa");
      st().setTheme("dark");
    };
    void run();
    return () => {
      stop = true;
    };
  }, [tour]);
  useEffect(() => {
    const pages = ["status", "recordings", "map", "camera", "live", "software"] as const;
    const onKey = (e: KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
      const st = useStore.getState();
      if (e.key.toLowerCase() === "r") {
        e.preventDefault();
        if (st.selected) void st.refresh(st.selected, e.shiftKey);
        return;
      }
      const n = Number(e.key);
      if (n >= 1 && n <= pages.length && st.selected && st.boards[st.selected]?.snapshot) {
        e.preventDefault();
        st.go(pages[n - 1]);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  const connected = !!board?.snapshot;
  return (
    <div className="flex h-full overflow-hidden">
      <Sidebar />
      <div className="flex min-w-0 flex-1 flex-col">
        <TopBar />
        {page === "live" ? (
          // ground control fills the window: the map is the page (it works without a board, for replays)
          <main ref={mainRef} className="relative min-h-0 flex-1 overflow-hidden">
            <ErrorBoundary resetKey={`${page}${connected}`}>
              <Suspense fallback={<div className="skeleton h-full" />}>
                <LivePage />
              </Suspense>
            </ErrorBoundary>
          </main>
        ) : (
        <main ref={mainRef} className="min-h-0 flex-1 overflow-y-auto">
          <div className="mx-auto max-w-[1360px] px-6 py-6">
            <NetworkBanner />
            {connected && <PowerBanner />}
            <ErrorBoundary resetKey={`${page}${connected}`}>
              {!connected && <BoardsHome />}
              {connected && page === "status" && <StatusPage />}
              {connected && page === "recordings" && <RecordingsPage />}
              {connected && page === "map" && (
                <Suspense fallback={<div className="skeleton h-64" />}>
                  <MapPage />
                </Suspense>
              )}
              {connected && page === "camera" && (
                <Suspense fallback={<div className="skeleton h-64" />}>
                  <CameraPage />
                </Suspense>
              )}
              {connected && page === "software" && <SoftwarePage />}
            </ErrorBoundary>
          </div>
        </main>
        )}
      </div>
      <DownloadsDock />
      <Wizard />
      <WizardResumeChip />
      <PlanDialog />
      <BoardDialogs />
      <Toasts />
    </div>
  );
}
