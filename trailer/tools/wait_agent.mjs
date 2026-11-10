// Waits until the agent's turn ends or it asks for something, then says which.
//   node wait_agent.mjs [max minutes=90]
import { connect } from "./cdp.mjs";

const until = Date.now() + Number(process.argv[2] ?? 90) * 60000;
let idle = 0;
while (Date.now() < until) {
  const c = await connect();
  const s = await c.js(`(() => {
    const thread = document.getElementById("thread");
    return {
      state: document.getElementById("agentstate")?.innerText ?? "",
      buttons: [...thread.querySelectorAll("button")].filter((b) => b.offsetParent).map((b) => b.innerText.trim()),
    };
  })()`);
  c.close();
  if (s.buttons.length) { console.log(`buttons: ${s.buttons.join(" | ")}`); process.exit(0); }
  idle = s.state.trim() ? 0 : idle + 1;
  if (idle >= 3) { console.log("turn ended"); process.exit(0); }
  await new Promise((r) => setTimeout(r, 10000));
}
console.log("still working");
