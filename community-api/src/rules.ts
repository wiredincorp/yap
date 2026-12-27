// Yap's own checks (community/src/rules.rs), compiled to WebAssembly.
import module from "./rules.wasm";
import { No } from "./http.ts";

interface Rules {
  memory: WebAssembly.Memory;
  room(length: number): number;
  ask(at: number, length: number): number;
  answer_at(): number;
}

let rules: Rules | undefined;

function ask<T>(question: Record<string, string>, status = 422): T {
  const bytes = new TextEncoder().encode(JSON.stringify(question));
  let answer: { ok: T } | { error: string };
  try {
    rules ??= new WebAssembly.Instance(module).exports as unknown as Rules;
    const at = rules.room(bytes.length);
    new Uint8Array(rules.memory.buffer, at, bytes.length).set(bytes);
    const length = rules.ask(at, bytes.length);
    const kept = new Uint8Array(rules.memory.buffer, rules.answer_at(), length);
    answer = JSON.parse(new TextDecoder().decode(kept));
  } catch (error) {
    // Its memory may be in any state now.
    rules = undefined;
    throw error;
  }
  if ("error" in answer) throw new No(status, answer.error);
  return answer.ok;
}

export interface Plugin {
  classId: string;
  name: string;
  vendor: string;
  version: string;
}

export interface Examined {
  title: string;
  titleKey: string;
  about: string;
  license: string;
  tags: string[];
  effects: string[];
  plugins: Plugin[];
  tone: number[];
  fingerprint: string;
  odd: boolean;
  /** The package, written anew from what was checked. */
  package: string;
}

export const examine = (text: string, creator: string) =>
  ask<Examined>({ ask: "package", package: text, creator });
export const checkHandle = (handle: string) => ask<null>({ ask: "handle", handle });
export const checkTag = (tag: string) => ask<null>({ ask: "tag", tag }, 400);
export const words = (text: string) => ask<string[]>({ ask: "words", text });
