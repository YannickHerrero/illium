//! Applet runtime: schedules data providers, holds their JSON, compiles the
//! Slint views on demand and shows them as anchored popups.
mod traffic;
#[cfg(test)]
mod view_tests;
mod web;
use super::{Event, EventSender, native, shell};
use crate::{
    applets::{self, Applet},
    config::Config,
    layout::Rect,
};
use slint::ComponentHandle;
use slint_interpreter::{ComponentDefinition, ComponentInstance, Value};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
#[cfg(test)]
mod scheduling_tests;
fn set_colors(instance: &ComponentInstance, theme: &crate::config::Theme) {
    for (prop, value) in [
        ("bg", &theme.background),
        ("surface", &theme.surface),
        ("overlay", &theme.overlay),
        ("fg", &theme.text),
        ("muted", &theme.subtext),
        ("accent", &theme.accent),
        ("green", &theme.green),
        ("yellow", &theme.yellow),
        ("red", &theme.red),
    ] {
        let _ = instance.set_property(
            prop,
            Value::Brush(slint::Brush::SolidColor(shell::color(value))),
        );
    }
}
pub struct Entry {
    pub applet: Applet,
    generation: u64,
    fingerprint: Option<Vec<(std::path::PathBuf, Vec<u8>)>>,
    pub icon: Option<slint::Image>,
    sprite: Option<(applets::sprite::Sprite, slint::Image)>,
    /// File the loaded icon came from, so data refreshes only reload on a change.
    icon_file: Option<String>,
    pub data: serde_json::Value,
    /// When `data` arrived, for a `timer` counting up between two runs.
    received: Instant,
    pub error: Option<String>,
    running: bool,
    traffic: Option<traffic::Monitor>,
    pending_actions: VecDeque<String>,
    due: Instant,
    interval: Duration,
    definition: Option<ComponentDefinition>,
    instance: Option<ComponentInstance>,
    /// Replaces `definition`/`instance` when the manifest names a `web` page.
    web: Option<web::View>,
}
fn web_manifest(m: &applets::Manifest) -> bool {
    m.web.is_some() || m.site.is_some()
}
/// The entry's web view, created when an earlier attempt failed.
fn web_view<'a>(
    e: &'a mut Entry,
    theme: &crate::config::Theme,
    tx: &EventSender,
) -> Result<Option<&'a web::View>, String> {
    if !web_manifest(&e.applet.manifest) {
        return Ok(None);
    }
    if e.web.is_none() {
        let view = web::View::new(&e.applet, e.generation, theme, tx)?;
        if e.data != serde_json::Value::Null {
            view.data(&e.data);
        }
        view.error(e.error.as_deref().unwrap_or_default());
        e.web = Some(view);
    }
    Ok(e.web.as_ref())
}
fn instantiate(e: &mut Entry, tx: &EventSender) -> Result<ComponentInstance, String> {
    if e.definition.is_none() {
        e.definition = Some(compile(&e.applet)?);
    }
    if let Some(instance) = &e.instance {
        return Ok(instance.clone_strong());
    }
    let instance = e
        .definition
        .as_ref()
        .unwrap()
        .create()
        .map_err(|error| error.to_string())?;
    let tx = tx.clone();
    let name = e.applet.name.clone();
    let generation = e.generation;
    let _ = instance.set_callback("action", move |args| {
        let _ = tx.send(Event::AppletAction(
            name.clone(),
            generation,
            action_argument(args),
        ));
        Value::Void
    });
    e.instance = Some(instance.clone_strong());
    Ok(instance)
}
/// Loads the icon the manifest names for the entry's current data, when it changed.
fn refresh_icon(e: &mut Entry) {
    let file = applets::icon_file(&e.applet.manifest.icon, &e.data);
    if file == e.icon_file {
        return;
    }
    e.icon = file.as_ref().and_then(|name| {
        slint::Image::load_from_path(&e.applet.dir.join(name))
            .map_err(|err| tracing::warn!(applet = %e.applet.name, %err, "applet icon not loaded"))
            .ok()
    });
    e.icon_file = file;
}
fn load_sprite(applet: &Applet) -> Option<(applets::sprite::Sprite, slint::Image)> {
    let name = applet.manifest.sprite.as_ref()?;
    let load = || -> Result<_, String> {
        if applets::icon_file(name, &serde_json::Value::Null).as_ref() != Some(name) {
            return Err("sprite must be a plain filename".into());
        }
        let bytes = crate::files::read_config(&applet.dir.join(name))?;
        let pack = applets::sprite::Sprite::parse(
            std::str::from_utf8(&bytes).map_err(|e| e.to_string())?,
        )?;
        let image = slint::Image::load_from_path(&applet.dir.join(&pack.sheet))
            .map_err(|e| e.to_string())?;
        let size = image.size();
        if size.width != pack.frame_width * pack.columns
            || size.height != pack.frame_height * pack.rows
        {
            return Err("sprite sheet dimensions do not match pack".into());
        }
        Ok((pack, image))
    };
    load()
        .map_err(
            |error| tracing::warn!(applet = applet.name, %error, "sprite unavailable; using icon"),
        )
        .ok()
}
pub struct Runtime {
    pub entries: Vec<Entry>,
    /// Name of the applet whose view is shown.
    pub open: Option<String>,
    pending: Option<Rect>,
    pending_since: Option<Instant>,
    keyboard_focus: bool,
    tx: EventSender,
    generation: u64,
}
impl Runtime {
    pub fn new(tx: EventSender) -> Self {
        Self {
            entries: vec![],
            open: None,
            pending: None,
            pending_since: None,
            keyboard_focus: false,
            tx,
            generation: 0,
        }
    }
    /// Loads the applets the bar references; data of applets that stay is kept.
    pub fn load(&mut self, c: &Config) {
        self.close();
        self.generation = self.generation.wrapping_add(1);
        let mut previous = std::mem::take(&mut self.entries);
        for loaded in applets::referenced(
            &c.home,
            &[&c.bar.left, &c.bar.center, &c.bar.right, &c.bar.drawer],
        ) {
            let applet = match loaded {
                Ok(a) => a,
                Err(e) => {
                    tracing::warn!(%e, "applet skipped");
                    continue;
                }
            };
            let fingerprint = crate::files::applet_snapshot(&applet.dir).ok();
            let old = previous
                .iter()
                .position(|e| e.applet.name == applet.name)
                .map(|index| previous.swap_remove(index));
            if fingerprint.is_some()
                && old
                    .as_ref()
                    .is_some_and(|entry| entry.fingerprint == fingerprint)
            {
                let entry = old.unwrap();
                if let Some(instance) = &entry.instance {
                    set_colors(instance, &c.theme);
                }
                if let Some(view) = &entry.web {
                    view.theme(&c.theme);
                }
                // Keep generation, running worker, action queue, due time and
                // instance together. In-flight results remain valid for this entry.
                self.entries.push(entry);
                continue;
            }
            let mut entry = Entry {
                generation: self.generation,
                fingerprint,
                interval: applets::interval(&applet.manifest.interval)
                    .unwrap_or(Duration::from_secs(60)),
                icon: None,
                sprite: load_sprite(&applet),
                icon_file: None,
                received: old.as_ref().map_or_else(Instant::now, |o| o.received),
                data: old.map_or(serde_json::Value::Null, |o| o.data),
                error: None,
                running: false,
                traffic: applet.manifest.wifi_traffic.then(traffic::Monitor::default),
                pending_actions: VecDeque::new(),
                due: Instant::now(),
                definition: None,
                instance: None,
                web: None,
                applet,
            };
            refresh_icon(&mut entry);
            // Created now so the first opening finds the page loaded.
            if let Err(error) = web_view(&mut entry, &c.theme, &self.tx) {
                tracing::warn!(applet = entry.applet.name, %error, "web view not created");
            }
            self.entries.push(entry);
        }
    }
    /// Prepare before announcing desktop readiness, not in an allegedly idle
    /// interactive tick: interpreter compilation cannot be preempted on this UI.
    /// Failures are isolated and will be reported/retried by an explicit opening.
    pub fn prepare_views(&mut self, c: &Config) {
        let started = Instant::now();
        for e in &mut self.entries {
            if web_manifest(&e.applet.manifest) {
                continue;
            }
            match instantiate(e, &self.tx) {
                Ok(instance) => {
                    set_colors(&instance, &c.theme);
                    let _ = instance.set_property("open", Value::Bool(false));
                    shell::prewarm(&instance);
                }
                Err(error) => {
                    tracing::warn!(applet = e.applet.name, %error, "view preparation failed")
                }
            }
        }
        tracing::info!(
            elapsed_ms = started.elapsed().as_millis(),
            count = self.entries.len(),
            "applet views prepared before desktop readiness"
        );
    }
    /// Recolor existing views without resetting providers, data, intervals or compiled definitions.
    pub fn apply_theme(&self, c: &Config) {
        for entry in &self.entries {
            if let Some(instance) = &entry.instance {
                set_colors(instance, &c.theme);
            }
            if let Some(view) = &entry.web {
                view.theme(&c.theme);
            }
        }
    }
    pub fn is_applet(&self, name: &str) -> bool {
        self.entries.iter().any(|e| e.applet.name == name)
    }
    /// The applet that opens when the built-in `module` is clicked.
    pub fn attached(&self, module: &str) -> Option<String> {
        self.entries
            .iter()
            .find(|e| e.applet.manifest.attach.as_deref() == Some(module))
            .map(|e| e.applet.name.clone())
    }
    /// Bar label and icon for an applet module; attached applets have none.
    pub fn item(&self, name: &str) -> Option<(String, Option<slint::Image>)> {
        let e = self
            .entries
            .iter()
            .find(|e| e.applet.name == name && e.applet.manifest.attach.is_none())?;
        let timer = e
            .applet
            .manifest
            .timer
            .as_ref()
            .and_then(|t| applets::timer(t, &e.data, e.received.elapsed()));
        let label = match (&e.error, timer, &e.applet.manifest.label) {
            (Some(_), _, _) => "!".into(),
            (None, Some(timer), _) => timer,
            (None, None, Some(t)) => applets::label(t, &e.data),
            (None, None, None) => String::new(),
        };
        Some((label, e.icon.clone()))
    }
    pub fn pulse(&self, name: &str) -> bool {
        self.entries
            .iter()
            .find(|e| e.applet.name == name)
            .and_then(|e| Some((e, e.applet.manifest.pulse.as_ref()?)))
            .is_some_and(|(e, t)| e.error.is_none() && applets::label(t, &e.data) == "true")
    }
    pub fn sprite(&self, name: &str) -> shell::SpriteFrame {
        let Some(entry) = self.entries.iter().find(|e| e.applet.name == name) else {
            return Default::default();
        };
        let Some((pack, image)) = &entry.sprite else {
            return Default::default();
        };
        let animation = pack.animation(&entry.data);
        shell::SpriteFrame {
            sheet: image.clone(),
            frame_width: pack.frame_width as i32,
            frame_height: pack.frame_height as i32,
            display_height: pack.display_height as i32,
            interval_ms: pack.interval_ms as i32,
            row: animation.row as i32,
            frames: animation.frames as i32,
        }
    }
    /// Starts the providers that are due.
    pub fn tick(&mut self) {
        let now = Instant::now();
        for i in 0..self.entries.len() {
            let e = &mut self.entries[i];
            if let Some(traffic) = &mut e.traffic {
                traffic.poll(
                    &e.applet.name,
                    e.generation,
                    self.open.as_deref() == Some(&e.applet.name),
                    &self.tx,
                );
            }
            // A remote site has no provider: nothing to run.
            if self.entries[i].applet.manifest.site.is_none()
                && !self.entries[i].running
                && self.entries[i].due <= now
            {
                self.refresh(i, None);
            }
        }
    }
    pub fn action(&mut self, name: &str, generation: u64, action: Option<String>) {
        if let Some(i) = self
            .entries
            .iter()
            .position(|e| e.applet.name == name && e.generation == generation)
        {
            self.refresh(i, action);
        }
    }
    fn refresh(&mut self, index: usize, action: Option<String>) {
        let e = &mut self.entries[index];
        if e.running {
            if let Some(action) = action {
                if e.applet.manifest.provider.as_deref() == Some("builtin:volume") {
                    // Periodic reads never queue behind user intent. Consecutive
                    // absolute slider values replace each other, unlike mute toggles.
                    if action == "levels" {
                        return;
                    }
                    if matches!(action.as_str(), "refresh" | "") {
                        if e.pending_actions.len() < 8
                            && !e.pending_actions.iter().any(|a| a == "refresh")
                        {
                            e.pending_actions.push_back("refresh".into());
                        }
                        return;
                    }
                    // Explicit user intent outranks the single deferred list read.
                    e.pending_actions.retain(|a| a != "refresh");
                    for prefix in ["set ", "input-set "] {
                        if action.starts_with(prefix)
                            && e.pending_actions
                                .back()
                                .is_some_and(|last| last.starts_with(prefix))
                        {
                            e.pending_actions.pop_back();
                        }
                    }
                }
                if e.pending_actions.len() < 8 {
                    e.pending_actions.push_back(action);
                } else {
                    tracing::warn!(applet = %e.applet.name, "applet action queue full");
                }
            }
            return;
        }
        e.due = Instant::now() + e.interval;
        if let Some(provider) = &e.applet.manifest.provider
            && !matches!(provider.as_str(), "builtin:volume" | "builtin:battery" | "builtin:wifi")
        {
            let result = builtin(provider, action.as_deref());
            let name = e.applet.name.clone();
            let generation = e.generation;
            self.apply(&name, generation, result);
            return;
        }
        e.running = true;
        if let Some(instance) = &e.instance {
            let _ = instance.set_property("busy", Value::Bool(true));
        }
        if let Some(view) = &e.web {
            view.busy(true);
        }
        let generation = e.generation;
        let name = e.applet.name.clone();
        let command = applets::command(&e.applet);
        let env = applets::environment(&e.applet);
        let dir = e.applet.dir.clone();
        let tx = self.tx.clone();
        let provider = e.applet.manifest.provider.clone();
        let full_audio = !e.data["outputs"].is_array();
        std::thread::spawn(move || {
            let result = match provider.as_deref() {
                Some("builtin:volume") => super::audio::query(action.as_deref(), full_audio),
                Some("builtin:battery") => super::battery::query(action.as_deref()),
                Some("builtin:wifi") => super::wifi::query(action.as_deref()),
                _ => run(&command, &env, &dir, action.as_deref()),
            };
            let mut event = Event::AppletData(name, generation, result);
            loop {
                match tx.send(event) {
                    Ok(()) => break,
                    Err(std::sync::mpsc::TrySendError::Full(e)) => {
                        event = e;
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(std::sync::mpsc::TrySendError::Disconnected(_)) => break,
                }
            }
        });
    }
    /// Stores a provider result and pushes it to the open view.
    pub fn apply(&mut self, name: &str, generation: u64, result: Result<String, String>) {
        let Some(index) = self
            .entries
            .iter()
            .position(|e| e.applet.name == name && e.generation == generation)
        else {
            return;
        };
        let e = &mut self.entries[index];
        e.running = false;
        if let Some(instance) = &e.instance {
            let _ = instance.set_property("busy", Value::Bool(false));
        }
        if let Some(view) = &e.web {
            view.busy(false);
        }
        match result.and_then(|text| {
            serde_json::from_str::<serde_json::Value>(&text)
                .map_err(|err| format!("invalid JSON: {err}"))
        }) {
            Ok(data) => {
                if e.applet.manifest.provider.as_deref() == Some("builtin:volume")
                    && let (Some(current), Some(fields)) =
                        (e.data.as_object_mut(), data.as_object())
                {
                    current.extend(fields.clone());
                } else {
                    e.data = data;
                }
                e.received = Instant::now();
                refresh_icon(e);
                if let Some(traffic) = &mut e.traffic {
                    let interface = if e.data["connected"].as_bool() == Some(true) {
                        e.data["interface_guid"].as_str().unwrap_or_default()
                    } else {
                        ""
                    };
                    traffic.select(interface);
                    traffic.merge(&mut e.data);
                }
                e.error = None;
                if let Some(instance) = &e.instance
                    && let Some(def) = &e.definition
                    && let Err(err) = set_data(instance, def, &e.data)
                {
                    e.error = Some(err);
                }
                if let Some(view) = &e.web {
                    view.data(&e.data);
                }
            }
            Err(err) => {
                tracing::warn!(applet = name, %err, "applet provider failed");
                e.error = Some(err);
            }
        }
        if let Some(instance) = &e.instance {
            let _ = instance.set_property(
                "provider-error",
                Value::String(e.error.clone().unwrap_or_default().into()),
            );
        }
        if let Some(view) = &e.web {
            view.error(e.error.as_deref().unwrap_or_default());
        }
        let next = e.pending_actions.pop_front();
        if (next.is_none() || e.applet.manifest.provider.as_deref() != Some("builtin:volume"))
            && let Some(instance) = &e.instance
        {
            // Audio reconciles after the latest intent; external providers
            // retain their existing per-result completion callback contract.
            let _ = instance.invoke("completed", &[]);
        }
        if let Some(view) = &e.web {
            view.completed();
        }
        if let Some(action) = next {
            self.refresh(index, Some(action));
        }
    }
    pub fn apply_traffic(
        &mut self,
        name: &str,
        generation: u64,
        interface: &str,
        result: Result<crate::traffic::Sample, String>,
    ) {
        let Some(e) = self
            .entries
            .iter_mut()
            .find(|e| e.applet.name == name && e.generation == generation)
        else {
            return;
        };
        let Some(traffic) = &mut e.traffic else {
            return;
        };
        if traffic.finish(interface, result) {
            e.due = Instant::now();
        }
        traffic.merge(&mut e.data);
        if let (Some(instance), Some(def)) = (&e.instance, &e.definition)
            && let Err(error) = set_data(instance, def, &e.data)
        {
            tracing::warn!(%error, "traffic view update failed");
        }
        if let Some(view) = &e.web {
            view.data(&e.data);
        }
    }
    /// Shows or hides the applet view under the bar module centered at logical `x`.
    pub fn toggle(&mut self, c: &Config, monitor: Rect, name: &str, x: i32) -> Result<(), String> {
        let started = Instant::now();
        if self.open.as_deref() == Some(name) {
            self.close();
            return Ok(());
        }
        self.close();
        let Some(e) = self.entries.iter_mut().find(|e| e.applet.name == name) else {
            return Err(format!("unknown applet {name}"));
        };
        if let Some(traffic) = &mut e.traffic {
            traffic.due = Instant::now();
            if let Some(data) = e.data.as_object_mut() {
                data.insert("receiving".into(), serde_json::json!("—"));
                data.insert("sending".into(), serde_json::json!("—"));
            }
        }
        if let Some(view) = web_view(e, &c.theme, &self.tx)? {
            if let Some(failure) = view.take_failure() {
                return Err(failure);
            }
            self.pending = Some(applet_rect(c, monitor, &e.applet.manifest.popup, x));
            self.pending_since = Some(started);
            self.open = Some(name.to_owned());
            return Ok(());
        }
        // A failed refresh must not make cached content inaccessible. Render
        // the error alongside the last snapshot and let opening request a retry.
        let instance = instantiate(e, &self.tx)?;
        let def = e.definition.as_ref().expect("compiled above");
        set_colors(&instance, &c.theme);
        let _ = instance.set_property("busy", Value::Bool(e.running));
        let _ = instance.set_property("has-data", Value::Bool(e.data != serde_json::Value::Null));
        let _ = instance.set_property(
            "provider-error",
            Value::String(e.error.clone().unwrap_or_default().into()),
        );
        if e.data != serde_json::Value::Null {
            set_data(&instance, def, &e.data)?;
        }
        let _ = instance.set_property("open", Value::Bool(true));
        let rect = applet_rect(c, monitor, &e.applet.manifest.popup, x);
        let _ = instance.set_property(
            "popup-width",
            Value::Number(super::dpi::logical(monitor, rect.w) as f64),
        );
        let _ = instance.set_property(
            "popup-height",
            Value::Number(super::dpi::logical(monitor, rect.h) as f64),
        );
        self.pending = Some(rect);
        self.pending_since = Some(started);
        shell::prepare(instance.window(), rect, !e.applet.manifest.focusable);
        instance.show().map_err(|err| err.to_string())?;
        self.open = Some(name.to_owned());
        Ok(())
    }
    /// Reloads the page of a web applet whose view exists; a never opened
    /// view has nothing to reload.
    pub fn reload(&self, name: &str) {
        if let Some(e) = self.entries.iter().find(|e| e.applet.name == name)
            && let Some(view) = &e.web
        {
            view.reload();
        }
    }
    /// Global Escape always dismisses the entire applet, including inner dialogs.
    pub fn escape(&mut self) {
        self.close();
    }
    pub fn close(&mut self) {
        if let Some(name) = self.open.take()
            && let Some(e) = self.entries.iter().find(|e| e.applet.name == name)
        {
            if let Some(view) = &e.web {
                view.hide();
            } else if let Some(instance) = &e.instance {
                let _ = instance.invoke("dismissed", &[]);
                let _ = instance.set_property("open", Value::Bool(false));
                let _ = instance.hide();
            }
        }
        self.pending = None;
        self.pending_since = None;
        self.keyboard_focus = false;
    }
    /// Keyboard hint activation may focus even a normally passive applet.
    pub fn focus_on_arrange(&mut self) {
        self.keyboard_focus = self.open.is_some();
    }
    /// Positions the view once its native window exists.
    pub fn arrange(&mut self) {
        let Some(r) = self.pending else { return };
        let Some(e) = self
            .open
            .as_ref()
            .and_then(|name| self.entries.iter().find(|e| e.applet.name == *name))
        else {
            self.pending = None;
            return;
        };
        if let Some(view) = &e.web {
            view.show(r, self.keyboard_focus || e.applet.manifest.focusable);
            self.pending = None;
            self.pending_since = None;
            return;
        }
        let Some(instance) = &e.instance else { return };
        let window = instance.window();
        if shell::id(window) == 0 {
            return;
        }
        shell::tool(window, !e.applet.manifest.focusable && !self.keyboard_focus);
        native::position(
            shell::id(window),
            r,
            Some(windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST),
        );
        if self.keyboard_focus || e.applet.manifest.focusable {
            native::focus(shell::id(window), false);
        }
        self.pending = None;
        if let Some(started) = self.pending_since.take() {
            tracing::debug!(
                applet = e.applet.name,
                elapsed_us = started.elapsed().as_micros(),
                "applet placement submitted"
            );
        }
    }
    pub fn owns(&self, id: isize) -> bool {
        self.entries.iter().any(|e| {
            e.instance
                .as_ref()
                .is_some_and(|i| shell::id(i.window()) == id)
                || e.web.as_ref().is_some_and(|v| v.window() == id)
        })
    }
}
/// The popup under the bar module centered at logical `x`, in physical pixels.
fn applet_rect(c: &Config, monitor: Rect, size: &applets::PopupSize, x: i32) -> Rect {
    popup_rect(
        monitor,
        (
            super::dpi::scale(monitor, size.width),
            super::dpi::scale(monitor, size.height),
        ),
        super::dpi::scale(monitor, c.bar.height),
        super::dpi::scale(monitor, 6),
        monitor.x + super::dpi::scale(monitor, x),
        c.bar.position == "top",
    )
}
fn popup_rect(
    monitor: Rect,
    requested: (i32, i32),
    bar: i32,
    gap: i32,
    center: i32,
    top: bool,
) -> Rect {
    let w = requested.0.clamp(1, monitor.w.max(1));
    let h = requested.1.clamp(1, (monitor.h - bar - gap * 2).max(1));
    Rect {
        x: (center - w / 2).clamp(monitor.x, monitor.x + monitor.w - w),
        y: if top {
            monitor.y + bar + gap
        } else {
            monitor.y + monitor.h - bar - gap - h
        },
        w,
        h,
    }
}
/// One string preserves legacy actions; multiple strings use unambiguous JSON.
fn action_argument(args: &[Value]) -> Option<String> {
    let strings = args
        .iter()
        .map(|value| match value {
            Value::String(s) => Some(s.as_str()),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    match strings.as_slice() {
        [] => None,
        [only] => Some((*only).to_owned()),
        _ => serde_json::to_string(&strings).ok(),
    }
}
fn compile(applet: &Applet) -> Result<ComponentDefinition, String> {
    let mut compiler = slint_interpreter::Compiler::new();
    compiler.set_include_paths(vec![applet.dir.clone()]);
    let result = spin_on::spin_on(compiler.build_from_path(applet.dir.join("view.slint")));
    if result.has_errors() {
        let text = result
            .diagnostics()
            .map(|d| d.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        return Err(format!("view.slint: {text}"));
    }
    result
        .component("View")
        .or_else(|| {
            result
                .component_names()
                .next()
                .and_then(|n| result.component(n))
        })
        .ok_or_else(|| "view.slint exports no component".to_owned())
}
fn set_data(
    instance: &ComponentInstance,
    def: &ComponentDefinition,
    data: &serde_json::Value,
) -> Result<(), String> {
    let Some((_, (ty, _))) = def.properties_and_callbacks().find(|(n, _)| n == "data") else {
        return Ok(());
    };
    let value = slint_interpreter::json::value_from_json(&ty, &prune(data, &ty))
        .map_err(|e| format!("data does not match the view's `data` property: {e}"))?;
    instance
        .set_property("data", value)
        .map_err(|e| format!("cannot set data: {e:?}"))?;
    let _ = instance.set_property("has-data", Value::Bool(true));
    Ok(())
}
/// Drops JSON fields the view does not declare, so providers may print more
/// than a view consumes; the converter rejects unknown fields otherwise.
fn prune(data: &serde_json::Value, ty: &i_slint_compiler::langtype::Type) -> serde_json::Value {
    use i_slint_compiler::langtype::Type;
    match (data, ty) {
        (serde_json::Value::Object(fields), Type::Struct(declared)) => serde_json::Value::Object(
            fields
                .iter()
                .filter_map(|(k, v)| {
                    let key = k.replace('_', "-");
                    declared
                        .fields
                        .get(key.as_str())
                        .map(|t| (key, prune(v, t)))
                })
                .collect(),
        ),
        (serde_json::Value::Array(items), Type::Array(inner)) => {
            serde_json::Value::Array(items.iter().map(|v| prune(v, inner)).collect())
        }
        _ => data.clone(),
    }
}
/// Runs the provider hidden, bounded in time and output, in the applet folder.
fn run(
    command: &[String],
    env: &[(String, String)],
    dir: &std::path::Path,
    action: Option<&str>,
) -> Result<String, String> {
    use std::{io::Read, os::windows::process::CommandExt};
    let (program, args) = command.split_first().ok_or("empty command")?;
    let mut child = std::process::Command::new(program)
        .args(args)
        .args(action)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .creation_flags(0x08000000)
        .spawn()
        .map_err(|e| format!("cannot start {program}: {e}"))?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let stderr = child.stderr.take().ok_or("no stderr")?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout
            .take((applets::MAX_OUTPUT_BYTES + 1) as u64)
            .read_to_end(&mut out);
        let mut err = Vec::new();
        let _ = stderr.take(4096).read_to_end(&mut err);
        (out, err)
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > applets::TIMEOUT => {
                let _ = child.kill();
                return Err(format!(
                    "provider timed out after {}s",
                    applets::TIMEOUT.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    };
    let (out, err) = reader.join().map_err(|_| "reader failed")?;
    if out.len() > applets::MAX_OUTPUT_BYTES {
        return Err("provider output exceeds 64 KiB".into());
    }
    if !status.success() {
        let err = String::from_utf8_lossy(&err).trim().to_owned();
        return Err(if err.is_empty() {
            format!("provider exited with {status}")
        } else {
            err.lines().take(3).collect::<Vec<_>>().join(" ")
        });
    }
    String::from_utf8(out).map_err(|e| e.to_string())
}
/// Data for `builtin:clock` and `builtin:system`, without a child process.
/// These answer on the UI thread and ignore the view's action; the volume,
/// battery and Wi-Fi providers act on it from a worker thread.
fn builtin(provider: &str, action: Option<&str>) -> Result<String, String> {
    match provider {
        "builtin:clock" => Ok(clock().to_string()),
        "builtin:system" => Ok(system().to_string()),
        "builtin:volume" => super::audio::query(action, true),
        other => Err(format!("unknown provider {other}")),
    }
}
fn clock() -> serde_json::Value {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let leap = t.wYear % 4 == 0 && (t.wYear % 100 != 0 || t.wYear % 400 == 0);
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ][usize::from(t.wMonth.clamp(1, 12)) - 1];
    // Monday-first column of the 1st: Windows counts Sunday as 0.
    let first = (i32::from(t.wDayOfWeek) - i32::from(t.wDay) + 1).rem_euclid(7);
    let first = (first + 6) % 7;
    let mut weeks = Vec::new();
    let mut week = Vec::new();
    for _ in 0..first {
        week.push(serde_json::json!({"day": 0, "current": false, "today": false}));
    }
    for day in 1..=days {
        week.push(serde_json::json!({"day": day, "current": true, "today": day == t.wDay}));
        if week.len() == 7 {
            weeks.push(serde_json::Value::Array(std::mem::take(&mut week)));
        }
    }
    if !week.is_empty() {
        while week.len() < 7 {
            week.push(serde_json::json!({"day": 0, "current": false, "today": false}));
        }
        weeks.push(serde_json::Value::Array(week));
    }
    let moment = crate::clock::Moment {
        weekday: t.wDayOfWeek as u8,
        day: t.wDay as u8,
        month: t.wMonth as u8,
        hour: t.wHour as u8,
        minute: t.wMinute as u8,
        second: t.wSecond as u8,
    };
    serde_json::json!({
        "year": t.wYear, "month": t.wMonth, "day": t.wDay, "weekday": t.wDayOfWeek,
        "hour": t.wHour, "minute": t.wMinute, "second": t.wSecond,
        "month_name": crate::clock::format("%B", moment),
        "weekday_name": crate::clock::format("%A", moment),
        "time": crate::clock::format("%H:%M", moment),
        "weeks": weeks,
    })
}
fn system() -> serde_json::Value {
    let (available, total, load) = super::status::memory_status().unwrap_or((0.0, 0.0, 0));
    let battery = super::status::battery_status();
    serde_json::json!({
        "cpu": super::status::cpu_percent().unwrap_or(0),
        "memory_available_gb": (available * 10.0).round() / 10.0,
        "memory_total_gb": (total * 10.0).round() / 10.0,
        "memory_load": load,
        "battery": battery.map_or(-1, |(p, _)| i32::from(p)),
        "plugged": battery.is_some_and(|(_, ac)| ac),
        "processors": std::thread::available_parallelism().map_or(0, |n| n.get()),
    })
}
