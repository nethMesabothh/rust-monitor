import { useEffect, useState } from "react";
import { AuthError, getJson, type AlertRow, type ProcessInfo, type Report, type Sample } from "./api";
import { Chart } from "./Chart";
import { CloseProgram } from "./Close";
import { Meter } from "./Meter";
import { bytes, duration, level, percent, rate } from "./format";

interface Props {
  agentId: string;
  token: string;
  onAuthError: () => void;
  /** Personal mode: show the Close buttons and the slow-PC helper. */
  canClose?: boolean;
  /** Active alerts of this machine (for the helper). */
  alerts?: AlertRow[];
}

const REFRESH_MS = 2000;
// The server stores one history sample per 10 s, so asking every 2 s would be waste.
const HISTORY_EVERY = 5;

export function Detail({ agentId, token, onAuthError, canClose = false, alerts = [] }: Props) {
  const [report, setReport] = useState<Report | null>(null);
  const [samples, setSamples] = useState<Sample[]>([]);

  useEffect(() => {
    let stopped = false;
    let tick = 0;
    setReport(null);
    setSamples([]);

    const load = async () => {
      const id = encodeURIComponent(agentId);
      try {
        const wantHistory = tick % HISTORY_EVERY === 0;
        tick++;
        const [r, h] = await Promise.all([
          getJson<Report>(`/api/v1/hosts/${id}`, token),
          wantHistory ? getJson<Sample[]>(`/api/v1/hosts/${id}/history`, token) : Promise.resolve(null),
        ]);
        if (stopped) return;
        setReport(r);
        if (h) setSamples(h);
      } catch (e) {
        if (e instanceof AuthError && !stopped) onAuthError();
        // other errors: keep showing the last data; the app header shows connection problems
      }
    };

    void load();
    const timer = setInterval(load, REFRESH_MS);
    return () => {
      stopped = true;
      clearInterval(timer);
    };
  }, [agentId, token, onAuthError]);

  if (!report) return <section id="detail"><p className="empty">Loading...</p></section>;

  const { info: i, metrics: m } = report;
  const close = canClose ? { token, onAuthError } : null;
  return (
    <section id="detail">
      <h2>{i.hostname}</h2>
      <p className="facts">
        {i.os_name} {i.os_version} | kernel {i.kernel_version} | {i.cpu_arch} | {m.logical_cores} cores | up{" "}
        {duration(i.uptime_secs)} | RAM {bytes(m.mem_used)} of {bytes(m.mem_total)} | disk {bytes(m.disk_used)} of{" "}
        {bytes(m.disk_total)}
      </p>
      {canClose && <Helper alerts={alerts} metrics={m} token={token} onAuthError={onAuthError} />}
      <div className="stats">
        <Stat label="CPU" value={m.cpu_percent} />
        <Stat label="Memory" value={m.mem_total > 0 ? (m.mem_used * 100) / m.mem_total : 0} />
        <Stat label="Disk" value={m.disk_total > 0 ? (m.disk_used * 100) / m.disk_total : 0} />
      </div>
      <div className="charts">
        <Chart title="CPU" samples={samples} max={100} fmtAxis={percent}
          series={[{ label: "CPU", key: "cpu", cls: "s0", fmt: percent }]} />
        <Chart title="Memory" samples={samples} max={100} fmtAxis={percent}
          series={[{ label: "Memory", key: "mem", cls: "s1", fmt: percent }]} />
        <Chart title="Disk" samples={samples} max={100} fmtAxis={percent}
          series={[{ label: "Disk", key: "disk", cls: "s2", fmt: percent }]} />
        <Chart title="Network" samples={samples} fmtAxis={bytes}
          series={[
            { label: "down", key: "rx", cls: "s3", fmt: rate },
            { label: "up", key: "tx", cls: "s4", fmt: rate },
          ]} />
      </div>
      {m.drives && m.drives.length > 0 && (
        <>
          <h2>Drives</h2>
          <table className="plain">
            <thead>
              <tr><th>Drive</th><th>Used</th><th>Full</th></tr>
            </thead>
            <tbody>
              {m.drives.map((d) => (
                <tr key={d.name}>
                  <td>{d.name}</td>
                  <td className="num-cell">{bytes(d.used)} of {bytes(d.total)}</td>
                  <td><Meter value={d.total > 0 ? (d.used * 100) / d.total : 0} /></td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      )}
      <Programs title="Top programs by CPU" programs={m.top_processes} close={close} />
      <Programs title="Top programs by memory" programs={m.top_memory ?? []} close={close} />
    </section>
  );
}

function Stat({ label, value }: { label: string; value: number }) {
  return (
    <div className="stat">
      <span className="big">{Math.round(value)}<small>%</small></span>
      <span className="lbl">{label}</span>
      <span className="track"><span className={`fill ${level(value)}`} style={{ width: `${Math.max(0, Math.min(100, value))}%` }} /></span>
    </div>
  );
}

/** Name, with "(x14)" when several copies run: Chrome is one line, not twenty. */
export function programLabel(p: ProcessInfo): string {
  return p.count && p.count > 1 ? `${p.name} (x${p.count})` : p.name;
}

interface CloseProps {
  token: string;
  onAuthError: () => void;
}

/** In plain words: what is wrong and who causes it, with the Close button next to it. */
function Helper({ alerts, metrics: m, token, onAuthError }: CloseProps & { alerts: AlertRow[]; metrics: Report["metrics"] }) {
  const tips = alerts.flatMap((a): { key: string; problem: string; p: ProcessInfo; use: string }[] => {
    const problem = a.message.split(":")[0];
    if (a.kind === "cpu") {
      const p = m.top_processes[0];
      return p && p.cpu_percent >= 5 ? [{ key: a.kind, problem, p, use: `uses ${p.cpu_percent.toFixed(0)}% of your processor` }] : [];
    }
    if (a.kind === "memory") {
      const p = m.top_memory?.[0];
      return p && p.memory > 0 ? [{ key: a.kind, problem, p, use: `uses ${bytes(p.memory)} of memory` }] : [];
    }
    return [];
  });
  if (tips.length === 0) return null;
  return (
    <div className="helper" aria-label="What is slowing your PC">
      {tips.map((t) => (
        <p key={t.key}>
          <b>{t.problem}.</b> {programLabel(t.p)} {t.use}.{" "}
          <CloseProgram name={t.p.name} count={t.p.count} token={token} onAuthError={onAuthError} />
        </p>
      ))}
    </div>
  );
}

function Programs({ title, programs, close }: { title: string; programs: ProcessInfo[]; close: CloseProps | null }) {
  return (
    <>
      <h2>{title}</h2>
      {programs.length === 0 ? (
        <p className="empty">No data yet.</p>
      ) : (
        <table>
          <thead>
            <tr><th>Program</th><th>CPU</th><th>Memory</th>{close && <th></th>}</tr>
          </thead>
          <tbody>
            {programs.map((p) => (
              <tr key={p.name}>
                <td>{programLabel(p)}</td>
                <td className="num-cell">{p.cpu_percent.toFixed(1)}%</td>
                <td className="num-cell">{bytes(p.memory)}</td>
                {close && (
                  <td className="act">
                    <CloseProgram name={p.name} count={p.count} token={close.token} onAuthError={close.onAuthError} />
                  </td>
                )}
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </>
  );
}
