//! Changing the daemon's settings.

use std::path::Path;

use hauler_engine as engine;
use hauler_ipc::{Event, Handoff, RpcError, Settings, SettingsPatch};

use super::{Manager, internal};

impl Manager {
    pub fn set_settings(&self, patch: SettingsPatch) -> Result<Settings, RpcError> {
        let invalid = |m: &str| RpcError::new(RpcError::INVALID_PARAMS, m);
        let mut inner = self.inner.lock().unwrap();
        let mut s = inner.settings.clone();
        let patch_touches_history = patch.history_days.is_some();
        if let Some(v) = patch.max_active {
            if v == 0 {
                return Err(invalid("max_active must be at least 1"));
            }
            s.max_active = v;
        }
        if let Some(v) = patch.connections {
            if !(1..=32).contains(&v) {
                return Err(invalid("connections must be 1 to 32"));
            }
            s.connections = v;
        }
        if let Some(v) = patch.download_dir {
            if !Path::new(&v).is_absolute() || !Path::new(&v).is_dir() {
                return Err(invalid("download_dir must be an existing absolute directory"));
            }
            s.download_dir = v;
        }
        if let Some(v) = patch.global_limit {
            s.global_limit = v;
        }
        if let Some(v) = patch.pause_on_metered {
            s.pause_on_metered = v;
        }
        if let Some(v) = patch.history_days {
            if v > 36_500 {
                return Err(invalid("history_days must be at most 36500"));
            }
            s.history_days = v;
        }
        if let Some(v) = patch.scrub_headers {
            s.scrub_headers = v;
        }
        if let Some(v) = patch.https_only {
            s.https_only = v;
        }
        // Apps and package tools need their file in a fixed place, so they can't be asked.
        if patch.handoff_apps == Some(Handoff::Ask) || patch.handoff_system == Some(Handoff::Ask) {
            return Err(invalid("ask is only for browser downloads"));
        }
        s.handoff_apps = patch.handoff_apps.unwrap_or(s.handoff_apps);
        s.handoff_browser = patch.handoff_browser.unwrap_or(s.handoff_browser);
        s.handoff_system = patch.handoff_system.unwrap_or(s.handoff_system);
        if let Some(v) = patch.scan_downloads {
            s.scan_downloads = v;
        }
        if let Some(v) = patch.min_free {
            s.min_free = v;
        }
        let mut new_client = None;
        if let Some(v) = patch.proxy {
            let v = v.trim().to_owned();
            if v != s.proxy {
                new_client = Some(engine::client_with_proxy(&v).map_err(|e| invalid(&e.to_string()))?);
            }
            s.proxy = v;
        }
        if let Some(v) = patch.categories {
            s.categories = v;
        }
        if let Some(v) = patch.quiet_hours {
            let v = v.trim().to_owned();
            if !v.is_empty() && hauler_ipc::parse_quiet_hours(&v).is_none() {
                return Err(invalid("quiet_hours must be HH:MM-HH:MM (or empty for none)"));
            }
            s.quiet_hours = v;
        }
        if let Some(v) = patch.quiet_limit {
            s.quiet_limit = v;
        }
        if let Some(v) = patch.extract {
            s.extract = v;
        }
        if let Some(v) = patch.when_done {
            if !matches!(v.as_str(), "" | "suspend" | "poweroff") {
                return Err(invalid("when_done must be empty, suspend or poweroff"));
            }
            if v != s.when_done {
                Self::cancel_when_done(&mut inner);
            }
            s.when_done = v;
        }
        self.store.save_settings(&s).map_err(internal)?;
        if let Some(c) = new_client {
            // Downloads already running keep their connections; the next ones use the new proxy.
            *self.client.lock().unwrap() = c;
        }
        let network_before = inner.network();
        inner.settings = s.clone();
        inner.quiet = self.quiet_now(&inner.settings);
        self.global.set_rate(inner.effective_limit());
        let network = inner.network();
        drop(inner);
        self.emit(Event::Settings { settings: s.clone() });
        if network != network_before {
            self.emit(Event::Network { network });
        }
        if patch_touches_history {
            self.prune_history();
        }
        if s.scrub_headers {
            self.forget_headers();
        }
        self.wake.notify_one();
        Ok(s)
    }
}
