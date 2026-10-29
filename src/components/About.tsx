import { FolderOpen } from "lucide-react";

import { useI18n } from "../i18n";
import { api } from "../lib/api";
import { useStore } from "../lib/store";
import { Button, Dialog, KV, Mono } from "./ui";

export function AboutDialog({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  const info = useStore((s) => s.appInfo);
  return (
    <Dialog
      open
      onClose={onClose}
      title={t.about.title}
      footer={
        <>
          {api.kind === "tauri" && (
            <Button className="me-auto" icon={<FolderOpen className="size-4" />} onClick={() => void api.openLogDir()}>
              {t.about.openLogs}
            </Button>
          )}
          <Button variant="primary" onClick={onClose}>
            {t.common.close}
          </Button>
        </>
      }
    >
      <div className="mb-3 text-[18px] font-bold">{t.app.name}</div>
      <dl className="divide-y divide-line/60">
        <KV k={t.about.version}>
          <Mono>{info?.version}</Mono>
        </KV>
        <KV k={t.about.probe}>
          <Mono>{info?.probe_version}</Mono>
        </KV>
        <KV k="OS">
          <Mono>{info?.platform}</Mono>
        </KV>
        <KV k={t.about.dataDir}>
          <Mono copy>{info?.data_dir}</Mono>
        </KV>
        <KV k={t.about.logDir}>
          <Mono copy>{info?.log_dir}</Mono>
        </KV>
      </dl>
    </Dialog>
  );
}
