// Settings > Audio and MIDI, and the wizard's Sound device step. Applying a different output or
// buffer restarts the output stream in Rust (src-tauri/src/audio.rs `restart`); if the new one
// fails to open, the old one comes back and the error shows here.
import { invoke } from "@tauri-apps/api/core";
import { audioPatch, bufferChoices, bufferText, defaultDeviceLabel, deviceChoices, rateLine, type AudioState } from "./model";
import { saveSettings, settings } from "./store";
import { errText, esc, guarded, type Mounted } from "./ui";

/// `detailed` adds the buffer size and the sample rate (Settings); the wizard step has only the
/// output and **Test sound**.
export function mountAudio(host: HTMLElement, opts: { detailed: boolean }): Mounted {
  let st: AudioState | null = null;
  let dead = false;

  host.innerHTML = `<div class="srow"><label for="aout">Output</label><select id="aout"></select></div>`
    + (opts.detailed ? `<div class="srow"><label for="abuf">Buffer</label><select id="abuf"></select></div>`
      + `<div class="srow"><label>Sample rate</label><span class="val" id="arate"></span></div>` : "")
    + `<div class="srow"><label></label><div><button id="atest">Test sound</button></div></div><div class="serr" id="aerr"></div>`;
  const out = host.querySelector<HTMLSelectElement>("#aout")!;
  const buf = host.querySelector<HTMLSelectElement>("#abuf");
  const rate = host.querySelector<HTMLElement>("#arate");
  const err = host.querySelector<HTMLElement>("#aerr")!;
  const test = host.querySelector<HTMLButtonElement>("#atest")!;

  function fill() {
    if (!st || dead) return;
    const saved = settings().audio;
    const rows = deviceChoices(st.devices, saved.output);
    out.innerHTML = `<option value="">${esc(defaultDeviceLabel(st.devices))}</option>`
      + rows.map((r) => `<option value="${esc(r.value)}">${esc(r.label)}</option>`).join("");
    out.value = saved.output ?? "";
    if (buf) {
      const dev = st.devices.find((d) => d.name === (saved.output ?? st!.devices.find((x) => x.default)?.name));
      const sizes = bufferChoices(dev);
      if (saved.buffer && !sizes.includes(saved.buffer)) sizes.push(saved.buffer);
      sizes.sort((a, b) => a - b);
      buf.innerHTML = `<option value="">Automatic</option>` + sizes.map((n) => `<option value="${n}">${esc(bufferText(n, st!.open?.rate ?? st!.engine_rate))}</option>`).join("");
      buf.value = saved.buffer ? String(saved.buffer) : "";
    }
    if (rate) rate.textContent = rateLine(st.open, st.engine_rate);
    if (st.problem && !st.open) err.textContent = st.problem;
    test.disabled = !st.open;
  }

  async function refresh() {
    try {
      st = await invoke<AudioState>("audio_state");
    } catch (e) {
      err.textContent = errText(e);
      return;
    }
    fill();
  }

  async function apply() {
    const output = out.value || null;
    const buffer = buf && buf.value ? Number(buf.value) : null;
    out.disabled = true;
    if (buf) buf.disabled = true;
    const ok = await guarded(err, () => saveSettings(audioPatch(output, buffer)));
    out.disabled = false;
    if (buf) buf.disabled = false;
    await refresh();
    if (!ok) fill();
  }

  out.addEventListener("change", () => {
    // a different device has its own buffer sizes
    if (buf) buf.value = "";
    apply();
  });
  buf?.addEventListener("change", apply);
  test.addEventListener("click", () => guarded(err, () => invoke("audio_test")));
  refresh();
  return { dispose() { dead = true; host.innerHTML = ""; } };
}

/// The MIDI input ports, as a list. Recording opens them; this only shows what is plugged in.
export function mountMidi(host: HTMLElement): Mounted {
  host.innerHTML = `<div class="flist" id="mlist"></div><div class="srow bare"><button id="mrefresh">Refresh</button></div><div class="serr" id="merr"></div>`;
  const list = host.querySelector<HTMLElement>("#mlist")!;
  const err = host.querySelector<HTMLElement>("#merr")!;
  let dead = false;
  async function load() {
    err.textContent = "";
    try {
      const ports = await invoke<{ index: number; name: string }[]>("midi_ports");
      if (dead) return;
      list.innerHTML = ports.length
        ? ports.map((p) => `<div class="frow locked"><span class="p">${esc(p.name)}</span></div>`).join("")
        : `<div class="frow empty">No MIDI devices.</div>`;
    } catch (e) {
      list.innerHTML = "";
      err.textContent = errText(e);
    }
  }
  host.querySelector("#mrefresh")!.addEventListener("click", load);
  load();
  return { dispose() { dead = true; host.innerHTML = ""; } };
}
