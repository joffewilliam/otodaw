// Loads the scene named in the address (?scene=a) and lets the renderer step it frame by frame.
import * as eng from "./engine.js";

const raf = () => new Promise((r) => requestAnimationFrame(r));
try {
  await eng.load();
  const name = new URLSearchParams(location.search).get("scene");
  const scene = (await import(`./scenes/${name}.js`)).default(document.getElementById("stage"));
  window.info = { fps: eng.FPS, duration: scene.duration, audioStart: scene.audioStart };
  window.seek = async (f) => {
    scene.update(f / eng.FPS, f);
    await Promise.all(eng.pending.splice(0));
    await raf();
    await raf();
  };
  await window.seek(0);
  window.state = "ready";
} catch (e) {
  window.state = `error: ${e.stack ?? e}`;
}
