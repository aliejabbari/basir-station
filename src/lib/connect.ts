// Connecting to a board, with what follows: asking for the password, telling the operator when a board
// was swapped into the address or its host key changed, landing on the status page.

import { makeI18n } from "../i18n";
import { api, asError } from "./api";
import { fill } from "./format";
import { useStore } from "./store";
import type { ConnectResult, ProfileView } from "./types";

function afterConnect(r: ConnectResult) {
  const st = useStore.getState();
  const { t } = makeI18n(st.lang, true);
  const o = r.observation;
  const id = r.snapshot.report.identity;
  const serial = id?.serial ?? "—";
  const hostname = id?.hostname ?? "—";
  if (o?.key.kind === "changed") {
    st.setBoardUi({ kind: "security", result: r, previous: o.key.previous });
    return;
  }
  if (o?.slot.kind === "swapped") {
    st.toast({ kind: "warn", title: fill(t.security.swapped, { address: hostname, serial, hostname, previous: o.slot.previous_hostname ?? o.slot.previous_serial }) });
  } else if (o?.key.kind === "new_board") {
    st.toast({ kind: "success", title: fill(t.security.newBoard, { serial, hostname }) });
  }
  if (o?.pin_mismatch) st.toast({ kind: "error", title: fill(t.security.pinMismatch, { expected: o.pin_mismatch, serial }) });
  st.go("status");
}

/** Connect to a saved board. The station tries the saved password and then every password that has
 * opened a board here; the operator is asked only when none of them works. */
export async function connectProfile(view: ProfileView, password?: string | null, remember = false): Promise<void> {
  const st = useStore.getState();
  const p = view.profile;
  if (password && remember) {
    try {
      await api.saveProfile(p, password);
    } catch (e) {
      st.toast({ kind: "warn", title: asError(e).message });
    }
  }
  const r = await st.connect(p.id, password ?? null);
  if (r) afterConnect(r);
  else if (["auth.need_password", "auth.rejected"].includes(useStore.getState().boards[p.id]?.error?.code ?? "")) st.setBoardUi({ kind: "password", view });
}

export function acceptNewKey(r: ConnectResult) {
  const serial = r.snapshot.report.identity?.serial;
  const st = useStore.getState();
  if (serial && r.host_key) void api.acceptHostKey(serial, r.host_key.fingerprint);
  st.setBoardUi(null);
  st.go("status");
}
