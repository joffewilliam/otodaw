//! `PluginHandle`: the control side of a `PluginDevice`. The app (model, UI) keeps one per plugin
//! device, keyed by the device id it gave the engine. Every call here runs off the audio thread;
//! none stops the sound except `restart`, which runs while the plugin is silent anyway.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use plughost::client::Result;
use plughost::{EditorFit, Error, PluginInfo, PluginRef, Remote};

use crate::convert::ParamMap;
use crate::device::{DeviceStats, Notice, ParamEdit, Shared};

pub struct PluginHandle {
    shared: Arc<Shared>,
    notices: rtrb::Consumer<Notice>,
    edits: rtrb::Consumer<ParamEdit>,
    /// The last latency a notice went out for (the audio side and the host both report a change).
    noticed_latency: Option<u32>,
}

impl PluginHandle {
    pub(crate) fn new(shared: Arc<Shared>, notices: rtrb::Consumer<Notice>, edits: rtrb::Consumer<ParamEdit>) -> PluginHandle {
        PluginHandle { shared, notices, edits, noticed_latency: None }
    }

    pub fn info(&self) -> &PluginInfo {
        &self.shared.info
    }

    pub fn plugin_ref(&self) -> &PluginRef {
        &self.shared.plugin_ref
    }

    /// The parameters: `.plugin` as the host reports them (normalized defaults, flags, groups),
    /// `.engine` as the engine sees them (plain values). Same order and ids.
    pub fn params(&self) -> &ParamMap {
        &self.shared.map
    }

    /// Current plain value, from the cache the audio thread keeps (set values, automation and the
    /// plugin's own edits). None: no such parameter.
    pub fn value(&self, id: u32) -> Option<f64> {
        let i = self.shared.map.index(id)?;
        Some(self.shared.map.range(i).to_plain(self.shared.value(i)))
    }

    /// Current normalized 0..1 value.
    pub fn normalized(&self, id: u32) -> Option<f64> {
        self.shared.map.index(id).map(|i| self.shared.value(i))
    }

    pub fn to_plain(&self, id: u32, normalized: f64) -> Option<f64> {
        self.shared.map.index(id).map(|i| self.shared.map.range(i).to_plain(normalized))
    }

    pub fn to_normalized(&self, id: u32, plain: f64) -> Option<f64> {
        self.shared.map.index(id).map(|i| self.shared.map.range(i).to_normalized(plain))
    }

    /// The plugin's own text for a plain value ("440 Hz", "Saw").
    pub fn param_text(&self, id: u32, plain: f64) -> Result<String> {
        let v = self.to_normalized(id, plain).ok_or_else(|| Error::Plugin(format!("no parameter {id}")))?;
        self.shared.remote.param_text(id, v)
    }

    /// The plugin's whole state, while it plays. Also kept as the state `restart` loads.
    pub fn save_state(&self) -> Result<Vec<u8>> {
        let s = self.shared.remote.save_state()?;
        self.shared.control.lock().unwrap().last_state = Some(s.clone());
        Ok(s)
    }

    /// The last state saved or loaded through the device or this handle.
    pub fn last_state(&self) -> Option<Vec<u8>> {
        self.shared.control.lock().unwrap().last_state.clone()
    }

    /// Loads a state while the plugin plays, then reads its values again.
    pub fn load_state(&self, state: &[u8]) -> Result<()> {
        self.shared.remote.load_state(state)?;
        self.shared.control.lock().unwrap().last_state = Some(state.to_vec());
        self.shared.refresh_values()?;
        self.shared.epoch.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    /// Opens the plugin's editor inside `parent` (an app window, on the UI thread). Returns its
    /// size. Reopened after a restart.
    pub fn open_editor(&self, parent: u64, fit: EditorFit) -> Result<(u32, u32)> {
        let r = self.shared.remote.open_editor(parent, fit)?;
        self.shared.control.lock().unwrap().editor_parent = Some((parent, fit));
        Ok(r)
    }

    /// Passes a new scale or monitor limit to the open editor. Returns its size.
    pub fn fit_editor(&self, fit: EditorFit) -> Result<(u32, u32)> {
        let r = self.shared.remote.fit_editor(fit)?;
        if let Some(e) = self.shared.control.lock().unwrap().editor_parent.as_mut() {
            e.1 = fit;
        }
        Ok(r)
    }

    pub fn close_editor(&self) -> Result<()> {
        self.shared.control.lock().unwrap().editor_parent = None;
        self.shared.remote.close_editor()
    }

    /// The pipe handle for other control calls (`get_param`, `query_latency`).
    pub fn remote(&self) -> &Remote {
        &self.shared.remote
    }

    /// Notices since the last call: crashes, stalls, latency changes, parameter list changes,
    /// restart requests, editor sizes. Call it often (the UI timer).
    pub fn poll(&mut self) -> Vec<Notice> {
        let mut out = Vec::new();
        while let Ok(n) = self.notices.pop() {
            match n {
                Notice::LatencyChanged { latency } => {
                    if Some(latency) != self.noticed_latency {
                        self.noticed_latency = Some(latency);
                        out.push(n);
                    }
                }
                n => out.push(n),
            }
        }
        while let Some(n) = self.shared.remote.poll_notice() {
            match n {
                plughost::Notice::LatencyChanged { latency, .. } => {
                    self.shared.latency.store(latency, Ordering::Relaxed);
                    if Some(latency) != self.noticed_latency {
                        self.noticed_latency = Some(latency);
                        out.push(Notice::LatencyChanged { latency });
                    }
                }
                plughost::Notice::ParamsChanged { .. } => {
                    let same = self.shared.remote.params().map(|p| self.shared.map.same_ids(&p)).unwrap_or(true);
                    let _ = self.shared.refresh_values();
                    out.push(Notice::ParamsChanged { list_changed: !same });
                }
                plughost::Notice::RestartRequested { .. } => out.push(Notice::RestartRequested),
                plughost::Notice::EditorResized { width, height, .. } => out.push(Notice::EditorResized { width, height }),
            }
        }
        // a crash the audio side hasn't seen (the device is not processing)
        if !self.shared.crashed.load(Ordering::Acquire) && !self.shared.remote.host().is_alive() {
            self.shared.crashed.store(true, Ordering::Release);
            if !self.shared.crash_reported.swap(true, Ordering::AcqRel) {
                let code = self.shared.cell.lock().exit_code();
                out.push(Notice::Crashed { exit_code: code });
            }
        }
        out
    }

    /// The plugin's own edits since the last call, oldest first: its editor's knob moves, for
    /// automation recording and the song file.
    pub fn edits(&mut self, mut f: impl FnMut(ParamEdit)) {
        while let Ok(e) = self.edits.pop() {
            f(e);
        }
    }

    pub fn stats(&self) -> DeviceStats {
        self.shared.stats()
    }

    /// The host process is running.
    pub fn is_alive(&self) -> bool {
        !self.shared.crashed.load(Ordering::Acquire) && self.shared.remote.host().is_alive()
    }

    pub fn crashed(&self) -> bool {
        self.shared.crashed.load(Ordering::Acquire)
    }

    /// The latency the plugin reports now, in frames.
    pub fn latency(&self) -> u32 {
        self.shared.latency.load(Ordering::Relaxed)
    }

    /// The last error from a call the engine made (prepare, set value, save state).
    pub fn last_error(&self) -> Option<String> {
        self.shared.control.lock().unwrap().last_error.clone()
    }

    /// False once the engine has freed the device.
    pub fn device_alive(&self) -> bool {
        self.shared.device_alive.load(Ordering::Acquire)
    }

    /// Starts the plugin again in a new host process: loads it, loads `state` (or the last saved
    /// state), prepares it as before and reopens its editor. A plugin that still runs (a hang)
    /// is killed first, with any plugins sharing its host. The device is silent until this
    /// returns, then plays on in the same graph. The value cache is read again.
    pub fn restart(&self, state: Option<&[u8]>) -> Result<()> {
        self.restart_with(state, &[])
    }

    /// After a crash: starts the plugin again (`restart`) with the last state, then gives it the
    /// values it had before the crash (the value cache: set values, automation and the plugin's
    /// own edits), before it plays again. Its editor is not reopened: the window that showed it
    /// opens it again (`open_editor`).
    pub fn recover(&self) -> Result<()> {
        let map = &self.shared.map;
        let values: Vec<(u32, f64)> = (0..map.len()).filter(|i| map.writable(*i)).map(|i| (map.plugin[i].id, self.shared.value(i))).collect();
        self.shared.control.lock().unwrap().editor_parent = None;
        self.restart_with(None, &values)
    }

    /// `restart`, then `values` (id, normalized) set while the device is still silent.
    fn restart_with(&self, state: Option<&[u8]>, values: &[(u32, f64)]) -> Result<()> {
        let state = match state {
            Some(s) => Some(s.to_vec()),
            None => self.last_state(),
        };
        let (setup, editor) = {
            let c = self.shared.control.lock().unwrap();
            (c.setup, c.editor_parent)
        };
        {
            let mut p = self.shared.cell.lock();
            if p.is_alive() {
                p.host().kill();
            }
            // Plugin::restart prepares again with the setup it had; a plugin never prepared (or
            // whose prepare failed) gets the device's setup
            p.restart(state.as_deref())?;
            if p.channels().is_none() {
                if let Some(s) = setup {
                    p.prepare(s)?;
                }
            }
            for (id, v) in values {
                p.set_param(*id, *v)?;
            }
            let lat = p.latency();
            self.shared.latency.store(lat, Ordering::Relaxed);
            self.shared.tail.store(p.tail(), Ordering::Relaxed);
        }
        if let Some(s) = state {
            self.shared.control.lock().unwrap().last_state = Some(s);
        }
        if let Some((parent, fit)) = editor {
            self.shared.remote.open_editor(parent, fit)?;
        }
        self.shared.refresh_values()?;
        self.shared.crashed.store(false, Ordering::Release);
        self.shared.crash_reported.store(false, Ordering::Release);
        self.shared.restarts.fetch_add(1, Ordering::Relaxed);
        self.shared.epoch.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }
}
