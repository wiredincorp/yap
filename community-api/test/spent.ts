// The Worker with a D1 that is used up after TEST_ROWS rows, as an account on
// the free plan is after five million in a day: it counts the rows D1 says it
// read and wrote, and then fails with D1's own words.
// https://developers.cloudflare.com/d1/observability/debug-d1/
import worker from "../src/index.ts";

let [read, written, asked] = [0, 0, 0];

const spent = (what: string) =>
  new Error(
    `D1_ERROR: Your account has exceeded D1's free tier daily row ${what} limit. Upgrade to a paid plan or wait until tomorrow (midnight UTC) to continue. See https://developers.cloudflare.com/d1/platform/limits/ for more details.`,
  );

function limited(d1: D1Database, most: { read: number; written: number }): D1Database {
  const check = (changes: boolean) => {
    asked++;
    if (read >= most.read) throw spent("read");
    if (changes && written >= most.written) throw spent("write");
  };
  const count = <T extends { meta: D1Meta }>(result: T): T => {
    read += result.meta.rows_read;
    written += result.meta.rows_written;
    return result;
  };
  const changes = (sql: string) => !/^\s*SELECT/i.test(sql);
  const real = new WeakMap<object, D1PreparedStatement>();
  return {
    prepare(sql: string) {
      let statement = d1.prepare(sql);
      const one = {
        sql,
        bind(...values: unknown[]) {
          statement = statement.bind(...values);
          real.set(one, statement);
          return one;
        },
        async all() {
          check(changes(sql));
          return count(await statement.all());
        },
        async run() {
          check(changes(sql));
          return count(await statement.run());
        },
      };
      return one;
    },
    async batch(statements: object[]) {
      check(true);
      const results = await d1.batch(statements.map((one) => real.get(one)!));
      return results.map(count);
    },
  } as unknown as D1Database;
}

export default {
  async fetch(request, env, context) {
    const vars = env as unknown as { TEST_READ: string; TEST_WRITTEN: string };
    const most = { read: Number(vars.TEST_READ), written: Number(vars.TEST_WRITTEN) };
    const response = await worker.fetch(request, { ...env, DB: limited(env.DB, most) }, context);
    response.headers.set("X-Asked", String(asked));
    return response;
  },
} satisfies ExportedHandler<Env>;
