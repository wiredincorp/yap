import { DurableObject } from "cloudflare:workers";

/** What goes to a PC, and what comes back with the same id. */
export type Question = { do: string } & Record<string, unknown>;
export type Answer = Record<string, unknown>;
/** Why there was no answer. */
export type Silence = "away" | "late" | "busy" | "broken";

const MOST_WAITING = 16;
const MOST_ANSWER = 8 * 1024 * 1024;

type Waiting = { line: WebSocket; done: (answer: Answer | Silence) => void };

/** One PC: the line it holds open, and the calls waiting for it. Nothing is
 * stored. Between calls it hibernates, which costs nothing. */
export class Pc extends DurableObject<Env> {
  private waiting = new Map<string, Waiting>();

  /** The PC arrives. index.ts has checked its key. */
  override async fetch(): Promise<Response> {
    const { 0: theirs, 1: ours } = new WebSocketPair();
    // One line each: the newest is the one that works.
    for (const old of this.ctx.getWebSockets()) {
      this.hangUp(old);
      old.close(4001, "replaced");
    }
    this.ctx.acceptWebSocket(ours);
    return new Response(null, { status: 101, webSocket: theirs });
  }

  async here(): Promise<boolean> {
    return this.line() !== undefined;
  }

  async ask(question: Question): Promise<Answer | Silence> {
    const line = this.line();
    if (!line) return "away";
    if (this.waiting.size >= MOST_WAITING) return "busy";
    const id = crypto.randomUUID();
    const answer = new Promise<Answer | Silence>((done) => this.waiting.set(id, { line, done }));
    const timer = setTimeout(() => this.settle(id, "late"), Number(this.env.PATIENCE) * 1000);
    try {
      line.send(JSON.stringify({ ...question, id }));
      return await answer;
    } catch {
      return "away";
    } finally {
      clearTimeout(timer);
      this.waiting.delete(id);
    }
  }

  override async webSocketMessage(line: WebSocket, message: string | ArrayBuffer): Promise<void> {
    if (typeof message !== "string" || message.length > MOST_ANSWER) return line.close(1009, "too much");
    let answer: Answer;
    try {
      answer = JSON.parse(message);
    } catch {
      return line.close(1007, "not JSON");
    }
    const id = answer?.id;
    // Only the line that was asked may answer.
    if (typeof id === "string" && this.waiting.get(id)?.line === line) this.settle(id, answer);
  }

  override async webSocketClose(line: WebSocket): Promise<void> {
    this.hangUp(line);
  }

  override async webSocketError(line: WebSocket): Promise<void> {
    this.hangUp(line);
  }

  private line(): WebSocket | undefined {
    return this.ctx.getWebSockets().find((line) => line.readyState === WebSocket.OPEN);
  }

  private settle(id: string, answer: Answer | Silence): void {
    this.waiting.get(id)?.done(answer);
  }

  private hangUp(line: WebSocket): void {
    for (const [id, one] of this.waiting) if (one.line === line) this.settle(id, "away");
  }
}

const LIFE = 10 * 60 * 1000;

/** One code that yap shows, and the PC it stands for. Good once. */
export class Code extends DurableObject<Env> {
  async keep(pc: string): Promise<boolean> {
    if (await this.ctx.storage.get("pc")) return false;
    await this.ctx.storage.put("pc", pc);
    await this.ctx.storage.setAlarm(Date.now() + LIFE);
    return true;
  }

  async take(): Promise<string | null> {
    const pc = await this.ctx.storage.get<string>("pc");
    if (!pc) return null;
    await this.ctx.storage.deleteAlarm();
    await this.ctx.storage.deleteAll();
    return pc;
  }

  override async alarm(): Promise<void> {
    await this.ctx.storage.deleteAll();
  }
}
