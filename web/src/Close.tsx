import { useState } from "react";
import { AuthError, postJson, type CloseOutcome } from "./api";

interface Props {
  /** The program's name, e.g. "chrome.exe". */
  name: string;
  /** How many copies run (Chrome often runs dozens). */
  count?: number;
  token: string;
  onAuthError: () => void;
}

type Step =
  | { kind: "idle" }
  | { kind: "ask" }
  | { kind: "working" }
  | { kind: "asked"; windows: number } // the gentle request was sent
  | { kind: "forced"; ended: number }
  | { kind: "problem"; text: string };

/**
 * A "Close" button for one program. It never acts on the first press: it asks first.
 * Gentle first (the program may offer to save); "Force close" is a separate, second press.
 */
export function CloseProgram({ name, count = 1, token, onAuthError }: Props) {
  const [step, setStep] = useState<Step>({ kind: "idle" });

  const send = async (force: boolean) => {
    setStep({ kind: "working" });
    try {
      const out = await postJson<CloseOutcome>("/api/v1/local/process/close", token, { name, force });
      setStep(force ? { kind: "forced", ended: out.ended } : { kind: "asked", windows: out.asked });
    } catch (e) {
      if (e instanceof AuthError) onAuthError();
      else setStep({ kind: "problem", text: (e as Error).message });
    }
  };

  const copies = count > 1 ? ` (${count} running)` : "";
  switch (step.kind) {
    case "idle":
      return (
        <button type="button" className="small" aria-label={`Close ${name}`} onClick={() => setStep({ kind: "ask" })}>
          Close
        </button>
      );
    case "ask":
      return (
        <span className="closing" role="group" aria-label={`Close ${name}?`}>
          <span>Close {name}{copies}? Unsaved work may be lost.</span>
          <button type="button" className="small" onClick={() => void send(false)}>Close</button>
          <button type="button" className="small quiet" onClick={() => setStep({ kind: "idle" })}>Cancel</button>
        </span>
      );
    case "working":
      return <span className="closing">Working...</span>;
    case "asked":
      return (
        <span className="closing" role="status">
          <span>
            {step.windows > 0
              ? `Asked ${name} to close.`
              : `${name} has no window to close.`}{" "}
            Still there?
          </span>
          <button type="button" className="small" onClick={() => void send(true)}>Force close</button>
          <button type="button" className="small quiet" onClick={() => setStep({ kind: "idle" })}>Done</button>
        </span>
      );
    case "forced":
      return (
        <span className="closing" role="status">
          <span>{step.ended > 0 ? `${name} was ended.` : `${name} could not be ended.`}</span>
          <button type="button" className="small quiet" onClick={() => setStep({ kind: "idle" })}>OK</button>
        </span>
      );
    case "problem":
      return (
        <span className="closing" role="alert">
          <span className="error">{step.text}</span>
          <button type="button" className="small quiet" onClick={() => setStep({ kind: "idle" })}>OK</button>
        </span>
      );
  }
}
