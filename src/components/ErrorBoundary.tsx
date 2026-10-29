import { RotateCcw, TriangleAlert } from "lucide-react";
import { Component, type ErrorInfo, type ReactNode } from "react";

import { makeI18n } from "../i18n";
import { useStore } from "../lib/store";

interface State {
  error: Error | null;
}

/** A page that throws shows this card instead of taking the whole window down. */
export class ErrorBoundary extends Component<{ children: ReactNode; resetKey?: string }, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("page error", error, info.componentStack);
  }

  componentDidUpdate(prev: { resetKey?: string }) {
    if (prev.resetKey !== this.props.resetKey && this.state.error) this.setState({ error: null });
  }

  render() {
    if (!this.state.error) return this.props.children;
    const s = useStore.getState();
    const { t } = makeI18n(s.lang, true);
    return (
      <div className="mx-auto mt-10 max-w-xl rounded-xl border border-crit/40 bg-crit-soft p-5">
        <div className="flex items-center gap-2 text-[15px] font-semibold text-crit">
          <TriangleAlert className="size-5" />
          {t.crash.title}
        </div>
        <p className="mt-2 text-[13px] text-muted">{t.crash.hint}</p>
        <pre className="mt-3 max-h-40 overflow-auto rounded-md bg-bg/60 p-2 font-mono text-[11.5px] text-fg/80" dir="ltr">
          {this.state.error.message}
        </pre>
        <button
          className="mt-3 inline-flex h-8 items-center gap-1.5 rounded-lg border border-line bg-raised px-3 text-[13px] hover:border-line-strong"
          onClick={() => this.setState({ error: null })}
        >
          <RotateCcw className="size-3.5" />
          {t.crash.retry}
        </button>
      </div>
    );
  }
}
