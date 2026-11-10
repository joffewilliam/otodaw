// Makes the app's page draw larger for the camera: a smaller logical size at a higher pixel
// ratio, filling the same window. The override lasts while this script's DevTools session is
// open, so it stays running until it is killed.
//   node scale.mjs <logical width> <logical height> <pixel ratio>
import { connect } from "./cdp.mjs";

const [w, h, dpr] = process.argv.slice(2).map(Number);
const c = await connect();
await c.cdp("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: dpr, mobile: false });
console.log(`page is ${w}x${h} at ${dpr}`);
setInterval(() => {}, 1 << 30);
