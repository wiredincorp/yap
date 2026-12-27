// The Worker, also saying how SQLite goes about each of its queries.
import worker from "../src/index.ts";

export default {
  async fetch(request, env, context) {
    const plans: string[][] = [];
    const watch = (statement: D1PreparedStatement, sql: string, values: unknown[] = []): D1PreparedStatement =>
      new Proxy(statement, {
        get(target, key) {
          if (key === "bind") return (...values: unknown[]) => watch(target.bind(...values), sql, values);
          if (key !== "all") return Reflect.get(target, key).bind(target);
          return async () => {
            const plan = env.DB.prepare(`EXPLAIN QUERY PLAN ${sql}`).bind(...values);
            plans.push((await plan.all<{ detail: string }>()).results.map((step) => step.detail));
            return target.all();
          };
        },
      });
    const DB = { prepare: (sql: string) => watch(env.DB.prepare(sql), sql) } as unknown as D1Database;
    const response = await worker.fetch(request, { ...env, DB }, context);
    response.headers.set("X-Plans", encodeURIComponent(JSON.stringify(plans)));
    return response;
  },
} satisfies ExportedHandler<Env>;
