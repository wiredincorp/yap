// Says where it is, and runs until standard input ends. For yap-mcp's tests.
import { serve } from "./serve.mjs";

const { url, stop } = await serve();
console.log(url);
process.stdin.resume().on("end", () => {
  stop();
  process.exit();
});
